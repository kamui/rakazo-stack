use std::io;
use std::net::{Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::os::fd::OwnedFd;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use crate::{
    docker::Docker, interrupt::Interrupt, lemonade_ui::BrowserUi, lemond, overrides,
    platform::Platform,
};

const MAX_CONNECTIONS: usize = 32;

enum Forwarder {
    Native(String),
    Compose(Command),
}

enum Connection {
    Native {
        browser: Arc<TcpStream>,
        upstream: Arc<TcpStream>,
        workers: [thread::JoinHandle<()>; 2],
    },
    Compose {
        browser: TcpStream,
        child: Child,
    },
}

impl Forwarder {
    fn connect(&mut self, browser: TcpStream) -> io::Result<Connection> {
        match self {
            Self::Native(project) => {
                Connection::native(browser, lemond::connect_management(project)?)
            }
            Self::Compose(command) => {
                let child = command
                    .stdin(OwnedFd::from(browser.try_clone()?))
                    .stdout(OwnedFd::from(browser.try_clone()?))
                    .stderr(Stdio::null())
                    .spawn()?;
                Ok(Connection::Compose { browser, child })
            }
        }
    }
}

fn copy_stream(from: Arc<TcpStream>, to: Arc<TcpStream>) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        let _ = io::copy(&mut &*from, &mut &*to);
        let _ = to.shutdown(Shutdown::Write);
    })
}

impl Connection {
    fn native(browser: TcpStream, upstream: TcpStream) -> io::Result<Self> {
        browser.set_nonblocking(false)?;
        let upstream = Arc::new(upstream);
        let browser = Arc::new(browser);
        let workers = [
            copy_stream(browser.clone(), upstream.clone()),
            copy_stream(upstream.clone(), browser.clone()),
        ];
        Ok(Self::Native {
            browser,
            upstream,
            workers,
        })
    }

    fn active(&mut self) -> bool {
        match self {
            Self::Native { workers, .. } => workers.iter().any(|worker| !worker.is_finished()),
            Self::Compose { child, .. } => matches!(child.try_wait(), Ok(None)),
        }
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        match self {
            Self::Native {
                browser, upstream, ..
            } => {
                let _ = browser.shutdown(Shutdown::Both);
                let _ = upstream.shutdown(Shutdown::Both);
            }
            Self::Compose { browser, child } => {
                let _ = browser.shutdown(Shutdown::Both);
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }
}

pub fn run(platform: Platform, folder: &Path) -> io::Result<()> {
    let (mut forward, assets) = if platform == Platform::MacOs {
        let project = overrides::compose_project();
        if lemond::port_holder(&project) != lemond::PortHolder::Lemond {
            return Err(io::Error::other(
                "the Instance's lemond isn't running on its stack port.",
            ));
        }
        let assets = lemond::management_assets(folder).map_err(io::Error::other)?;
        (Forwarder::Native(project), Some(assets))
    } else {
        let docker =
            Docker::find(platform).ok_or_else(|| io::Error::other("no Docker CLI was found."))?;
        let exec = || docker.compose(folder, ["exec", "-T", "lemonade-relay", "busybox"]);
        if !exec()
            .args([
                "wget",
                "-Y",
                "off",
                "-q",
                "-T",
                "5",
                "-O",
                "/dev/null",
                "http://lemonade:13305/live",
            ])
            .stdin(Stdio::null())
            .output()?
            .status
            .success()
        {
            return Err(io::Error::other(
                "couldn't reach Lemonade. Check that the Instance and its Lemonade relay are running.",
            ));
        }
        let mut forward = exec();
        forward.args(["nc", "lemonade", "13305"]);
        (Forwarder::Compose(forward), None)
    };
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    listener.set_nonblocking(true)?;
    let interrupt = Interrupt::catch()?;
    let api = listener.local_addr()?;
    let ui = assets
        .map(|assets| BrowserUi::start(assets, api))
        .transpose()?;
    println!(
        "Open http://{}/ in your browser.",
        ui.as_ref().map_or(api, |ui| ui.address)
    );
    println!("If prompted, use LEMONADE_API_KEY from ~/rakazo-stack/secrets.env.");
    println!(
        "Leave “Remember API key” off. If you saved the key, uncheck it and save, or clear site data for this URL."
    );
    println!("Close the browser tab, then press Ctrl+C to stop the temporary proxy.");

    let mut connections: Vec<Connection> = Vec::new();
    while !interrupt.caught() {
        connections.retain_mut(Connection::active);
        if connections.len() >= MAX_CONNECTIONS {
            thread::sleep(Duration::from_millis(50));
            continue;
        }
        match listener.accept() {
            Ok((socket, _)) => connections.push(forward.connect(socket)?),
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(50));
            }
            Err(err) => return Err(err),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    #[test]
    fn native_forwarding_preserves_half_close_and_stops_on_drop() {
        let pair = || {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            let peer = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
            peer.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            (peer, listener.accept().unwrap().0)
        };
        let (mut browser, incoming) = pair();
        let (mut server, upstream) = pair();
        incoming.set_nonblocking(true).unwrap();
        let connection = Connection::native(incoming, upstream).unwrap();
        browser.write_all(b"first").unwrap();
        let mut first = [0; 5];
        server.read_exact(&mut first).unwrap();
        assert_eq!(&first, b"first");
        server.write_all(b"ack").unwrap();
        let mut ack = [0; 3];
        browser.read_exact(&mut ack).unwrap();
        assert_eq!(&ack, b"ack");
        browser.write_all(b"second").unwrap();
        browser.shutdown(Shutdown::Write).unwrap();
        let mut request = String::new();
        server.read_to_string(&mut request).unwrap();
        assert_eq!(request, "second");
        server.write_all(b"response").unwrap();
        let mut response = [0; 8];
        browser.read_exact(&mut response).unwrap();
        assert_eq!(&response, b"response");
        drop(connection);
        assert_eq!(browser.read(&mut response).unwrap(), 0);
    }
}
