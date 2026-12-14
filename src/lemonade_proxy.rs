use std::io;
use std::net::{Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::os::fd::OwnedFd;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::Duration;

use crate::{
    docker::Docker, interrupt::Interrupt, lemonade_ui::BrowserUi, lemond, overrides,
    platform::Platform,
};

const MAX_CONNECTIONS: usize = 32;

struct Connection {
    socket: TcpStream,
    child: Child,
}

impl Drop for Connection {
    fn drop(&mut self) {
        let _ = self.socket.shutdown(Shutdown::Both);
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub fn run(platform: Platform, folder: &Path) -> io::Result<()> {
    let (mut forward, assets) = if platform == Platform::MacOs {
        if lemond::port_holder(&overrides::compose_project()) != lemond::PortHolder::Lemond {
            return Err(io::Error::other(
                "the Instance's lemond isn't running on its stack port.",
            ));
        }
        let mut forward = Command::new("/usr/bin/nc");
        forward.args(["127.0.0.1", &lemond::PORT.to_string()]);
        let assets = lemond::management_assets(folder).map_err(io::Error::other)?;
        (forward, Some(assets))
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
        (forward, None)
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
    println!("Press Ctrl+C to stop the temporary proxy.");

    let mut connections: Vec<Connection> = Vec::new();
    while !interrupt.caught() {
        connections.retain_mut(|connection| matches!(connection.child.try_wait(), Ok(None)));
        if connections.len() >= MAX_CONNECTIONS {
            thread::sleep(Duration::from_millis(50));
            continue;
        }
        match listener.accept() {
            Ok((socket, _)) => {
                let child = forward
                    .stdin(OwnedFd::from(socket.try_clone()?))
                    .stdout(OwnedFd::from(socket.try_clone()?))
                    .stderr(Stdio::null())
                    .spawn()?;
                connections.push(Connection { socket, child });
            }
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(50));
            }
            Err(err) => return Err(err),
        }
    }
    Ok(())
}
