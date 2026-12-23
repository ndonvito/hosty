//! A shell inside a container, in the browser.
use super::*;
use axum::{
    Extension,
    extract::{
        Path, WebSocketUpgrade,
        ws::{Message, WebSocket},
    },
    routing::any,
};
use futures_util::StreamExt;
use std::time::Duration;
use tokio::io::AsyncWriteExt;

pub fn routes() -> Router<Arc<Ctx>> {
    Router::new().route("/api/apps/{id}/terminal", any(app)).route("/api/databases/{id}/terminal", any(database))
}

/// Browsers let any website open a WebSocket here and send our cookie along,
/// so the page has to be our own.
fn same_origin(h: &HeaderMap) -> Result<(), ApiError> {
    let text = |k: header::HeaderName| h.get(k).and_then(|v| v.to_str().ok()).unwrap_or("").to_lowercase();
    let (origin, host) = (text(header::ORIGIN), text(header::HOST));
    if host.is_empty() || origin != format!("https://{host}") {
        return Err(ApiError(StatusCode::FORBIDDEN, "this page may not open a terminal".into()));
    }
    Ok(())
}
async fn app(State(ctx): Cx, Deployer(u): Deployer, Extension(v): Extension<Visitor>, h: HeaderMap, Path(id): Path<String>, ws: WebSocketUpgrade) -> Result<Response, ApiError> {
    same_origin(&h)?;
    let a = apps::load(&ctx, &u, &id).await?;
    apps::compose_needs_admin(&a, &u)?;
    audit(&ctx, &u, &v, "opened terminal", &a.name).await?;
    Ok(open(ctx, ws, h, a.container_id.context("deploy the app first")?, a.project_id))
}
async fn database(State(ctx): Cx, Deployer(u): Deployer, Extension(v): Extension<Visitor>, h: HeaderMap, Path(id): Path<String>, ws: WebSocketUpgrade) -> Result<Response, ApiError> {
    same_origin(&h)?;
    let d = data::load(&ctx, &u, &id).await?;
    audit(&ctx, &u, &v, "opened terminal", &d.name).await?;
    Ok(open(ctx, ws, h, d.container_id.context("the database is not ready yet")?, d.project_id))
}

fn open(ctx: Arc<Ctx>, ws: WebSocketUpgrade, headers: HeaderMap, container: String, project_id: String) -> Response {
    ws.max_message_size(256 * 1024).on_upgrade(async move |mut s| {
        if let Err(e) = run(&ctx, &mut s, &headers, &container, &project_id).await {
            _ = s.send(Message::Text(format!("\r\n{e:#}\r\n").into())).await;
        }
        _ = s.send(Message::Close(None)).await;
    })
}
/// Text messages from the browser hold the size, binary ones what was typed.
#[derive(Deserialize)]
struct Size {
    columns: u16,
    rows: u16,
}
async fn run(ctx: &Ctx, s: &mut WebSocket, headers: &HeaderMap, container: &str, project_id: &str) -> Result<()> {
    let mut t = ctx.docker.terminal(container).await?;
    let mut check = tokio::time::interval(Duration::from_secs(30));
    loop {
        tokio::select! {
            out = t.output.next() => match out {
                Some(b) => s.send(Message::Binary(b)).await?,
                None => break,
            },
            m = s.recv() => match m {
                Some(Ok(Message::Binary(b))) => t.input.write_all(&b).await?,
                Some(Ok(Message::Text(m))) => {
                    let z: Size = serde_json::from_str(&m)?;
                    ctx.docker.resize(&t.id, z.columns.clamp(1, 1000), z.rows.clamp(1, 1000)).await?;
                }
                Some(Ok(Message::Close(_)) | Err(_)) | None => break,
                Some(Ok(_)) => {}
            },
            // Signing out or losing access also closes open terminals.
            _ = check.tick() => {
                let ok = signed_in(headers, None, None, ctx, Role::Deployer).await.is_ok_and(|u| u.may_see(project_id));
                ensure!(ok, "You are signed out.");
                s.send(Message::Ping(Default::default())).await?;
            }
            () = ctx.stopping.cancelled() => break,
        }
    }
    // The shell would otherwise wait for input forever.
    _ = t.input.write_all(b"\x03\x04").await;
    _ = t.input.shutdown().await;
    Ok(())
}
