use std::fs::File;
use std::io;
use std::net::{Ipv4Addr, SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;

use tiny_http::{Header, Method, Request, Response, Server};

pub struct BrowserUi {
    server: Arc<Server>,
    pub address: SocketAddr,
}

impl BrowserUi {
    pub fn start(assets: PathBuf, api: SocketAddr) -> io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let address = listener.local_addr()?;
        let server = Arc::new(Server::from_listener(listener, None).map_err(io::Error::other)?);
        let worker = Arc::clone(&server);
        let host = address.to_string();
        // Lemonade's browser client reads its selected API endpoint from this origin's storage.
        let landing = format!(
            r#"<!doctype html><meta charset="utf-8"><script>localStorage.setItem('lemonade_base_url','http://{api}');location.replace('/app');</script>Enable browser storage to open Lemonade."#
        );
        thread::spawn(move || {
            for request in worker.incoming_requests() {
                let _ = serve(request, &host, &assets, &landing);
            }
        });
        Ok(Self { server, address })
    }
}

impl Drop for BrowserUi {
    fn drop(&mut self) {
        self.server.unblock();
    }
}

fn serve(request: Request, host: &str, assets: &Path, landing: &str) -> io::Result<()> {
    if !request
        .headers()
        .iter()
        .any(|h| h.field.equiv("Host") && h.value.as_str() == host)
    {
        return request.respond(Response::empty(400));
    }
    if !matches!(request.method(), Method::Get | Method::Head) {
        return request.respond(Response::empty(405));
    }
    let path = request.url().split('?').next().unwrap_or_default();
    let no_store = Header::from_bytes("Cache-Control", "no-store").unwrap();
    if path == "/" {
        return request.respond(
            Response::from_string(landing)
                .with_header(
                    Header::from_bytes("Content-Type", "text/html; charset=utf-8").unwrap(),
                )
                .with_header(no_store),
        );
    }
    let name = if path == "/app" {
        "index.html"
    } else {
        path.trim_start_matches('/')
    };
    if name.contains('/') || name == "." || name == ".." {
        return request.respond(Response::empty(404));
    }
    let mime = match Path::new(name).extension().and_then(|s| s.to_str()) {
        Some("html") => "text/html; charset=utf-8",
        Some("js") => "text/javascript",
        Some("css") => "text/css",
        Some("svg") => "image/svg+xml",
        Some("ico") => "image/x-icon",
        Some("woff2") => "font/woff2",
        Some("woff") => "font/woff",
        Some("ttf") => "font/ttf",
        _ => "application/octet-stream",
    };
    let asset = assets.join(name);
    if !asset
        .symlink_metadata()
        .is_ok_and(|metadata| metadata.is_file())
    {
        return request.respond(Response::empty(404));
    }
    let Ok(file) = File::open(asset) else {
        return request.respond(Response::empty(404));
    };
    request.respond(
        Response::from_file(file)
            .with_header(Header::from_bytes("Content-Type", mime).unwrap())
            .with_header(no_store),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn serves_only_the_web_assets_and_selects_the_temporary_api() {
        let work = tempfile::tempdir().unwrap();
        let assets = work.path().join("assets");
        fs::create_dir(&assets).unwrap();
        fs::write(assets.join("index.html"), "<title>Lemonade App</title>").unwrap();
        fs::write(assets.join("runtime.js"), "window.ready = true;").unwrap();
        fs::write(work.path().join("secrets.env"), "placeholder").unwrap();
        std::os::unix::fs::symlink("../secrets.env", assets.join("outside.txt")).unwrap();
        let api = SocketAddr::from((Ipv4Addr::LOCALHOST, 43321));
        let ui = BrowserUi::start(assets, api).unwrap();
        assert_eq!(ui.address.ip(), Ipv4Addr::LOCALHOST);
        let base = format!("http://{}", ui.address);
        let agent = crate::http::agent();
        let get = |path: &str| agent.get(format!("{base}{path}")).call().unwrap();
        let landing = get("/").body_mut().read_to_string().unwrap();
        assert!(landing.contains("lemonade_base_url','http://127.0.0.1:43321'"));
        assert!(landing.contains("location.replace('/app')"));
        assert_eq!(
            get("/app").body_mut().read_to_string().unwrap(),
            "<title>Lemonade App</title>"
        );
        let mut script = get("/runtime.js?v=1");
        assert_eq!(script.headers()["content-type"], "text/javascript");
        assert_eq!(
            script.body_mut().read_to_string().unwrap(),
            "window.ready = true;"
        );
        assert_eq!(get("/%2e%2e%2fsecrets.env").status(), 404);
        assert_eq!(get("/secrets.env").status(), 404);
        assert_eq!(get("/outside.txt").status(), 404);
        assert_eq!(
            agent
                .get(&base)
                .header("host", "example.org")
                .call()
                .unwrap()
                .status(),
            400
        );
    }
}
