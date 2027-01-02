//! Requests to Spotify: its GraphQL API and the services its own apps use, both over the
//! playback session. The public Web API is not involved.

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::Mutex,
    time::{Duration, Instant},
};

use bytes::Bytes;
use http::{HeaderMap, HeaderValue, Method, Request, StatusCode, header};
use http_body_util::BodyExt;
use librespot_core::{Error, Session, error::ErrorKind};
use serde_json::{Value, json};

const GRAPHQL: &str = "https://api-partner.spotify.com/pathfinder/v2/query";
const WEB_PLAYER: &str = "https://open.spotifycdn.com/cdn/build/web-player/";
/// Looking for new query IDs again, at the soonest.
const REFRESH_EVERY: Duration = Duration::from_secs(3600);

pub type Result<T> = std::result::Result<T, String>;

/// Spotify's queries go by the hash of their text. These come from the web player; when Spotify
/// retires one, they are looked up again and kept in a file.
pub struct Api {
    ids: Mutex<HashMap<String, String>>,
    file: PathBuf,
    refreshed: tokio::sync::Mutex<Option<Instant>>,
}

fn parse_ids(text: &str) -> HashMap<String, String> {
    serde_json::from_str(text).unwrap_or_default()
}

fn text(e: Error) -> String {
    match e.kind {
        ErrorKind::ResourceExhausted => "Spotify asks to slow down. Try again in a moment.".into(),
        ErrorKind::Unavailable | ErrorKind::DeadlineExceeded => "Spotify can't be reached.".into(),
        _ => e.to_string(),
    }
}

impl Api {
    pub fn new(file: PathBuf) -> Self {
        let mut ids = parse_ids(include_str!("ops.json"));
        if let Ok(newer) = std::fs::read_to_string(&file) {
            ids.extend(parse_ids(&newer));
        }
        Self {
            ids: Mutex::new(ids),
            file,
            refreshed: tokio::sync::Mutex::new(None),
        }
    }

    pub async fn query(&self, session: &Session, op: &str, variables: Value) -> Result<Value> {
        let mut again = true;
        loop {
            let id = self.ids.lock().unwrap().get(op).cloned();
            if let Some(id) = &id {
                match self.post(session, op, id, &variables).await? {
                    Some(data) => return Ok(data),
                    None => log::warn!("{op}: Spotify retired this query"),
                }
            }
            if !std::mem::take(&mut again) {
                return Err(format!("Spotify changed its {op} query."));
            }
            self.refresh(session, op, id).await?;
        }
    }

    /// The answer's `data`; `None` when Spotify no longer knows the ID.
    async fn post(
        &self,
        session: &Session,
        op: &str,
        id: &str,
        variables: &Value,
    ) -> Result<Option<Value>> {
        let token = session.login5().auth_token().await.map_err(text)?;
        let client_token = session.spclient().client_token().await.map_err(text)?;
        let body = json!({
            "operationName": op,
            "variables": variables,
            "extensions": { "persistedQuery": { "version": 1, "sha256Hash": id } },
        });
        let request = Request::post(GRAPHQL)
            .header(
                header::AUTHORIZATION,
                format!("Bearer {}", token.access_token),
            )
            .header("client-token", client_token)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Bytes::from(body.to_string()))
            .map_err(|e| e.to_string())?;
        let answer = match session.http_client().request(request).await {
            Ok(answer) => answer,
            // 412: librespot turns the status into an error
            Err(e) if e.kind == ErrorKind::FailedPrecondition => return Ok(None),
            Err(e) => return Err(text(e)),
        };
        if answer.status() == StatusCode::PRECONDITION_FAILED {
            return Ok(None);
        }
        let body = answer
            .into_body()
            .collect()
            .await
            .map_err(|e| e.to_string())?
            .to_bytes();
        let mut answer: Value = serde_json::from_slice(&body).map_err(|e| e.to_string())?;
        let data = answer["data"].take();
        if data.is_null() {
            let why = answer["errors"][0]["message"].as_str().unwrap_or("no data");
            return Err(format!("Spotify {op}: {why}"));
        }
        Ok(Some(data))
    }

    /// Finds the query IDs in the web player's scripts.
    async fn refresh(&self, session: &Session, op: &str, stale: Option<String>) -> Result<()> {
        let mut last = self.refreshed.lock().await;
        // Another request may have done this while we waited for the lock
        if self.ids.lock().unwrap().get(op).cloned() != stale {
            return Ok(());
        }
        if last.is_some_and(|t| t.elapsed() < REFRESH_EVERY) {
            return Err(format!("Spotify changed its {op} query."));
        }
        *last = Some(Instant::now());
        let page = tokio::task::spawn_blocking(web_player)
            .await
            .map_err(|e| e.to_string())??;
        let main =
            main_script(&page).ok_or("Spotify changed its web player; Sotto needs an update.")?;
        let main = self
            .fetch(session, &format!("{WEB_PLAYER}web-player.{main}.js"))
            .await?;
        let wanted: Vec<String> = parse_ids(include_str!("ops.json")).into_keys().collect();
        let mut found = HashMap::new();
        operations(&main, &wanted, &mut found);
        // One script at a time: they are large, and this is rare
        for chunk in chunks(&main) {
            if found.len() == wanted.len() {
                break;
            }
            if let Ok(js) = self.fetch(session, &format!("{WEB_PLAYER}{chunk}")).await {
                operations(&js, &wanted, &mut found);
            }
        }
        if found.is_empty() {
            return Err("Spotify changed its web player; Sotto needs an update.".into());
        }
        log::info!("{} query IDs looked up", found.len());
        if let Ok(json) = serde_json::to_string_pretty(&found) {
            let _ = std::fs::write(&self.file, json);
        }
        self.ids.lock().unwrap().extend(found);
        Ok(())
    }

    async fn fetch(&self, session: &Session, url: &str) -> Result<String> {
        let request = Request::get(url)
            .body(Bytes::new())
            .map_err(|e| e.to_string())?;
        let body = session
            .http_client()
            .request_body(request)
            .await
            .map_err(text)?;
        Ok(String::from_utf8_lossy(&body).into_owned())
    }

    /// A request to `spclient`, which serves Spotify's apps.
    pub async fn service(
        &self,
        session: &Session,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<Value> {
        self.ask(session, method, path, body).await.map_err(text)
    }

    /// The same, with `None` for what Spotify doesn't have.
    pub async fn find(
        &self,
        session: &Session,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<Option<Value>> {
        match self.ask(session, method, path, body).await {
            Ok(found) => Ok(Some(found)),
            Err(e) if e.kind == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(text(e)),
        }
    }

    async fn ask(
        &self,
        session: &Session,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> std::result::Result<Value, Error> {
        let mut headers = HeaderMap::new();
        let json = HeaderValue::from_static("application/json");
        headers.insert(header::ACCEPT, json.clone());
        headers.insert(header::CONTENT_TYPE, json);
        let body = body.map(|b| b.to_string());
        let answer = session
            .spclient()
            .request(
                &method,
                path,
                Some(headers),
                body.as_deref().map(str::as_bytes),
            )
            .await?;
        Ok(serde_json::from_slice(&answer).unwrap_or(Value::Null))
    }

    pub async fn image(&self, session: &Session, url: &str) -> Result<Bytes> {
        let request = Request::get(url)
            .body(Bytes::new())
            .map_err(|e| e.to_string())?;
        session
            .http_client()
            .request_body(request)
            .await
            .map_err(text)
    }
}

/// The web player's page. Spotify serves one without the queries to what it takes for a phone,
/// and librespot names itself in all its requests; so this doesn't go through it.
fn web_player() -> Result<String> {
    let desktop = concat!(
        "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) Chrome/140.0 Sotto/",
        env!("CARGO_PKG_VERSION")
    );
    let page = crate::web::get("https://open.spotify.com/", desktop)
        .map_err(|e| format!("Spotify's web player can't be reached. {e}"))?;
    Ok(String::from_utf8_lossy(&page).into_owned())
}

/// The hash in the name of the web player's main script, which has a stylesheet for a namesake.
fn main_script(page: &str) -> Option<&str> {
    page.split("web-player/web-player.")
        .skip(1)
        .find_map(|rest| {
            let (hash, rest) = rest.split_once('.')?;
            (rest.starts_with("js\"") && hash.bytes().all(|b| b.is_ascii_hexdigit()))
                .then_some(hash)
        })
}

fn between<'a>(text: &'a str, start: &str, end: &str) -> Option<&'a str> {
    let from = text.find(start)? + start.len();
    let len = text[from..].find(end)?;
    Some(&text[from..from + len])
}

/// The queries `js` declares, as `"name","query","<64 hex digits>"`.
fn operations(js: &str, wanted: &[String], found: &mut HashMap<String, String>) {
    for op in wanted {
        for kind in ["query", "mutation"] {
            let start = format!("\"{op}\",\"{kind}\",\"");
            if let Some(id) = between(js, &start, "\"")
                && id.len() == 64
                && id.bytes().all(|b| b.is_ascii_hexdigit())
            {
                found.insert(op.clone(), id.to_string());
            }
        }
    }
}

/// The scripts the main one loads: two maps from numbers, to names and to 8-digit hashes.
fn chunks(main: &str) -> Vec<String> {
    let mut names: HashMap<&str, &str> = HashMap::new();
    let mut hashes: Vec<(&str, &str)> = vec![];
    for piece in main.split('{').skip(1) {
        let Some(map) = piece.split('}').next() else {
            continue;
        };
        let entries: Option<Vec<(&str, &str)>> = map
            .split(',')
            .map(|e| {
                let (n, v) = e.split_once(':')?;
                n.parse::<u32>().ok()?;
                Some((n, v.strip_prefix('"')?.strip_suffix('"')?))
            })
            .collect();
        let Some(entries) = entries.filter(|e| e.len() >= 20) else {
            continue;
        };
        let hashed = |v: &str| v.len() == 8 && v.bytes().all(|b| b.is_ascii_hexdigit());
        if !entries.iter().all(|(_, v)| hashed(v)) {
            names.extend(entries);
        } else if hashes.is_empty() {
            // The first are the scripts', the stylesheets' come after
            hashes = entries;
        }
    }
    hashes
        .into_iter()
        .map(|(n, hash)| format!("{}.{hash}.js", names.get(n).unwrap_or(&n)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_main_script_is_not_mistaken_for_its_stylesheet() {
        let page = r#"<link href="https://x/web-player/web-player.f1f2f3bd.css"/>
            <script src="https://x/web-player/web-player.8f01dab7.js"></script>"#;
        assert_eq!(main_script(page), Some("8f01dab7"));
        assert_eq!(main_script("nothing"), None);
    }

    #[test]
    fn the_ids_built_in_are_complete() {
        let ids = parse_ids(include_str!("ops.json"));
        assert!(ids.len() > 30);
        assert!(ids.values().all(|id| id.len() == 64));
    }

    #[test]
    fn queries_are_found_by_name() {
        let id = "a1".repeat(32);
        let js = format!(
            r#"x=new l("home","query","{id}",null);y=new l("addToLibrary","mutation","{id}",null);z=("short","query","abc")"#
        );
        let mut found = HashMap::new();
        let wanted = ["home", "addToLibrary", "short", "absent"].map(String::from);
        operations(&js, &wanted, &mut found);
        assert_eq!(found.len(), 2);
        assert_eq!(found["home"], id);
    }

    #[test]
    fn scripts_are_named_by_both_maps() {
        let map = |f: &dyn Fn(u32) -> String| {
            let all: Vec<String> = (100..121).map(|i| format!("{i}:\"{}\"", f(i))).collect();
            format!("{{{}}}", all.join(","))
        };
        let names = map(&|i| {
            if i == 120 {
                "deadbeef0".into()
            } else {
                format!("route-{i}")
            }
        });
        let js = format!(
            "a=>({names})[a];b=>({})[b];c=>({})[c]",
            map(&|i| format!("{i:08x}")),
            map(&|i| format!("{:08x}", i + 999))
        );
        let all = chunks(&js);
        assert_eq!(all.len(), 21);
        assert_eq!(all[0], "route-100.00000064.js");
    }
}
