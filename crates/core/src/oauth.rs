//! Signing in to MCP servers. `rmcp` does what the MCP specification asks for; here is what is
//! left for an app: keeping the sign-ins and waiting for the browser.

use anyhow::{Context as _, Result, anyhow, bail, ensure};
use oauth2::TokenResponse as _;
use reqwest::Url;
use rmcp::transport::auth::{
    AuthClient, AuthError, AuthorizationManager, AuthorizationRequest, AuthorizationSession,
    CredentialRefreshGuard, CredentialStore, InMemoryCredentialStore, OAuthHttpClient,
    OAuthHttpClientFuture, OAuthHttpRequest, StoredCredentials, default_oauth_http_client,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::net::TcpListener;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::oneshot;

/// How long someone may take in the browser.
const SIGN_IN: Duration = Duration::from_secs(600);
/// An agent that gets a sign-in has to get by with it for a while.
const SOON: u64 = 120;

/// For servers where an app cannot register itself.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Client {
    pub client_id: String,
    /// Only for apps that are registered with one.
    pub client_secret: String,
    /// The one the registered redirect address has; any free one if not set.
    pub callback_port: u16,
    /// What the access is for, if not the address of the server. Empty for not saying it.
    pub resource: Option<String>,
    /// What to ask for, if the server does not say it.
    pub scopes: Vec<String>,
}

pub type Login = StoredCredentials;

/// Only the access, for a computer that has to use it but not renew it.
pub fn lent(access: String) -> Login {
    let token = json!({ "access_token": access, "token_type": "bearer" });
    serde_json::from_value(json!({ "client_id": "", "token_response": token }))
        .expect("has all that is needed")
}

/// A sign-in that is new, or `None` if it is of no use any more.
pub type Change = (String, Option<Login>);

/// Sign-ins by the address of the server.
pub struct Logins {
    known: Mutex<HashMap<String, Login>>,
    changes: UnboundedSender<Change>,
    /// Only one renewal at a time for a server, as a refresh token may work only once.
    renewing: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
}

impl Logins {
    /// The receiver gets changes that were not made with `set` or `forget`.
    pub fn new() -> (Arc<Self>, UnboundedReceiver<Change>) {
        let (changes, changed) = unbounded_channel();
        let logins = Self {
            known: Mutex::default(),
            changes,
            renewing: Mutex::default(),
        };
        (Arc::new(logins), changed)
    }

    pub fn set(&self, server: &str, login: Login) {
        self.known
            .lock()
            .expect("not poisoned")
            .insert(server.into(), login);
    }

    pub fn forget(&self, server: &str) {
        self.known.lock().expect("not poisoned").remove(server);
    }

    fn get(&self, server: &str) -> Option<Login> {
        self.known
            .lock()
            .expect("not poisoned")
            .get(server)
            .cloned()
    }

    pub fn has(&self, server: &str) -> bool {
        self.get(server).is_some()
    }

    pub fn access(&self, server: &str) -> Option<String> {
        let token = self.get(server)?.token_response?;
        Some(token.access_token().secret().clone())
    }

    /// The value of the `Authorization` header.
    pub fn header(&self, server: &str) -> Option<String> {
        Some(format!("Bearer {}", self.access(server)?))
    }

    /// Renews a sign-in that is about to end.
    pub async fn renew(self: &Arc<Self>, server: &str, client: &Client) -> Result<()> {
        let Some(login) = self.get(server) else {
            return Ok(());
        };
        let ends = || {
            let token = login.token_response.as_ref()?;
            token.refresh_token()?;
            Some(login.token_received_at? + token.expires_in()?.as_secs())
        };
        if ends().is_none_or(|end| end > crate::store::now() + SOON) {
            return Ok(());
        }
        let mut manager = manager(self, server, client).await?;
        if manager.initialize_from_store().await? {
            manager.refresh_token().await?;
        }
        Ok(())
    }
}

/// The sign-in of one server, as `rmcp` wants to have it.
struct Shelf {
    logins: Arc<Logins>,
    server: String,
}

#[async_trait::async_trait]
impl CredentialStore for Shelf {
    async fn load(&self) -> Result<Option<Login>, AuthError> {
        Ok(self.logins.get(&self.server))
    }

    async fn save(&self, login: Login) -> Result<(), AuthError> {
        self.logins.set(&self.server, login.clone());
        let _ = self.logins.changes.send((self.server.clone(), Some(login)));
        Ok(())
    }

    async fn clear(&self) -> Result<(), AuthError> {
        self.logins.forget(&self.server);
        let _ = self.logins.changes.send((self.server.clone(), None));
        Ok(())
    }

    async fn acquire_refresh_guard(&self) -> Result<Option<CredentialRefreshGuard>, AuthError> {
        let lock = {
            let mut locks = self.logins.renewing.lock().expect("not poisoned");
            locks.entry(self.server.clone()).or_default().clone()
        };
        let guard = lock.lock_owned().await;
        Ok(Some(CredentialRefreshGuard::new(guard)))
    }
}

/// Some servers refuse requests that do not say who asks.
pub const AGENT: &str = concat!("debil/", env!("CARGO_PKG_VERSION"));

/// What the library sends while it signs in, with the things it cannot be told.
struct Http<T> {
    inner: T,
    resource: Option<String>,
}

impl<T: OAuthHttpClient> OAuthHttpClient for Http<T> {
    fn execute(&self, mut asked: OAuthHttpRequest) -> OAuthHttpClientFuture<'_> {
        use reqwest::header::{CONTENT_LENGTH, CONTENT_TYPE, HeaderValue, USER_AGENT};
        let request = &mut asked.request;
        let headers = request.headers_mut();
        headers.insert(USER_AGENT, HeaderValue::from_static(AGENT));
        let form = headers.get(CONTENT_TYPE).is_some_and(|kind| {
            kind.as_bytes()
                .starts_with(b"application/x-www-form-urlencoded")
        });
        if let Some(resource) = self.resource.as_ref().filter(|_| form) {
            headers.remove(CONTENT_LENGTH);
            let mut url = Url::parse("http://form").expect("is an address");
            url.set_query(std::str::from_utf8(request.body()).ok());
            for_resource(&mut url, resource);
            *request.body_mut() = url.query().unwrap_or_default().into();
        }
        self.inner.execute(asked)
    }
}

/// Says what the access is for, or nothing if `resource` is empty.
fn for_resource(url: &mut Url, resource: &str) {
    let pairs = url.query_pairs().into_owned();
    let mut pairs: Vec<_> = pairs.filter(|(name, _)| name != "resource").collect();
    if !resource.is_empty() {
        pairs.push(("resource".into(), resource.into()));
    }
    url.query_pairs_mut().clear().extend_pairs(pairs);
}

async fn start(server: &str, client: &Client) -> Result<AuthorizationManager> {
    let http = Http {
        inner: default_oauth_http_client()?,
        resource: client.resource.clone(),
    };
    Ok(AuthorizationManager::new_with_oauth_http_client(server, Arc::new(http)).await?)
}

async fn manager(
    logins: &Arc<Logins>,
    server: &str,
    client: &Client,
) -> Result<AuthorizationManager> {
    let mut manager = start(server, client).await?;
    manager.set_credential_store(Shelf {
        logins: logins.clone(),
        server: server.into(),
    });
    Ok(manager)
}

/// An HTTP client that adds the sign-in to every request and renews it when needed.
pub async fn signed(
    logins: &Arc<Logins>,
    server: &str,
    client: &Client,
) -> Result<AuthClient<reqwest::Client>> {
    let mut manager = manager(logins, server, client).await?;
    // One that is only lent has no issuer, and nobody to renew it.
    if logins.get(server).is_some_and(|l| l.issuer.is_some())
        && let Err(error) = manager.initialize_from_store().await
    {
        log::warn!("sign-in to {server}: {error}");
    }
    Ok(AuthClient::new(http()?, manager))
}

/// The token and the headers from the config are for one server only, so it does not follow
/// to others.
pub fn http() -> Result<reqwest::Client> {
    let policy = reqwest::redirect::Policy::custom(|attempt| {
        let first = attempt.previous().first();
        let same = first.is_some_and(|url| url.origin() == attempt.url().origin());
        if same && attempt.previous().len() <= 10 {
            attempt.follow()
        } else {
            attempt.stop()
        }
    });
    let http = reqwest::Client::builder()
        .redirect(policy)
        .user_agent(AGENT);
    Ok(http.build()?)
}

/// Addresses come from the server, and one of them is opened in the browser.
fn checked(text: &str, what: &str) -> Result<Url> {
    let url = Url::parse(text).with_context(|| format!("{what} {text}"))?;
    let local = matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"));
    ensure!(
        url.scheme() == "https" || url.scheme() == "http" && local,
        "its {what} {text} is not encrypted"
    );
    Ok(url)
}

/// A sign-in that waits for the browser.
pub struct Pending {
    /// The page to open.
    pub page: String,
    listener: TcpListener,
    session: AuthorizationSession,
    store: InMemoryCredentialStore,
    state: String,
}

/// Signs in to an MCP server in the browser: `open` gets the page. `None` if `stop` is dropped.
pub async fn sign_in(
    server: &str,
    client: &Client,
    open: oneshot::Sender<String>,
    stop: oneshot::Receiver<()>,
) -> Option<Result<Login>> {
    let work = async {
        let pending = begin(server, client).await?;
        let _ = open.send(pending.page.clone());
        pending.finish().await
    };
    tokio::select! {
        login = work => Some(login),
        _ = stop => None,
    }
}

/// Finds out how to sign in to an MCP server.
pub async fn begin(server: &str, client: &Client) -> Result<Pending> {
    checked(server, "address")?;
    let mut manager = start(server, client).await?;
    let store = InMemoryCredentialStore::new();
    manager.set_credential_store(store.clone());
    let found = manager.resolve_metadata().await?;
    ensure!(
        found.source.is_discovered(),
        "the server does not say how to sign in. It may work without"
    );
    let about = found.metadata;
    checked(&about.token_endpoint, "token address")?;
    if client.client_id.is_empty() && about.registration_endpoint.is_none() {
        bail!(
            "the server only knows registered apps. Register one there with the address \
             http://127.0.0.1:8123/callback, and add \"oauth\": {{ \"clientId\": \"…\", \
             \"callbackPort\": 8123 }} to its config, with a \"clientSecret\" if it has one"
        );
    }
    manager.set_metadata(about);

    let scopes: Vec<_> = client.scopes.iter().map(String::as_str).collect();
    let scopes = manager.select_initial_scopes(&scopes).await;

    let listener = TcpListener::bind(("127.0.0.1", client.callback_port))
        .await
        .with_context(|| format!("port {} for the way back", client.callback_port))?;
    let port = listener.local_addr()?.port();
    let mut request = AuthorizationRequest::new(format!("http://127.0.0.1:{port}/callback"))
        .with_scopes(scopes)
        .with_client_name("Pairbench");
    if !client.client_id.is_empty() {
        request = request.with_preregistered_client(&client.client_id);
        if !client.client_secret.is_empty() {
            request = request.with_client_secret(&client.client_secret);
        }
    }
    let session = AuthorizationSession::new(manager, request).await;
    let session = session.map_err(|(_, error)| error)?;
    let mut page = checked(session.get_authorization_url(), "sign-in page")?;
    if let Some(resource) = &client.resource {
        for_resource(&mut page, resource);
    }
    let state = page.query_pairs().find(|(name, _)| name == "state");
    Ok(Pending {
        state: state.context("the sign-in has no state")?.1.into_owned(),
        page: page.into(),
        listener,
        session,
        store,
    })
}

impl Pending {
    /// Waits until the browser comes back.
    pub async fn finish(self) -> Result<Login> {
        let answer = tokio::time::timeout(SIGN_IN, self.answer())
            .await
            .context("nobody signed in within ten minutes")??;
        self.session.handle_callback_url(answer.as_str()).await?;
        let login = self.store.load().await?;
        login.context("the server gave no access")
    }

    async fn answer(&self) -> Result<Url> {
        loop {
            let (stream, _) = self.listener.accept().await?;
            let mut stream = BufReader::new(stream);
            let mut line = String::new();
            // Browsers open connections they never use.
            let read = tokio::time::timeout(Duration::from_secs(5), stream.read_line(&mut line));
            if !matches!(read.await, Ok(Ok(n)) if n > 0) {
                continue;
            }
            let result = self.callback(&line);
            let (status, text) = match &result {
                None => ("404 Not Found", "Nothing is here."),
                Some(Ok(_)) => ("200 OK", "You are signed in. You can close this page."),
                Some(Err(_)) => ("400 Bad Request", "The sign-in failed. Pairbench shows why."),
            };
            let page = format!("<!doctype html><title>Pairbench</title><p>{text}");
            let page = format!(
                "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\n\
                 Content-Length: {}\r\nConnection: close\r\n\r\n{page}",
                page.len()
            );
            let _ = stream.get_mut().write_all(page.as_bytes()).await;
            let _ = stream.get_mut().shutdown().await;
            if let Some(result) = result {
                return result;
            }
        }
    }

    /// The address in the first line of a request, if it is the answer to this sign-in.
    fn callback(&self, line: &str) -> Option<Result<Url>> {
        let target = line.split(' ').nth(1)?;
        let url = Url::parse("http://127.0.0.1").ok()?.join(target).ok()?;
        if url.path() != "/callback" {
            return None;
        }
        let query: HashMap<_, _> = url.query_pairs().into_owned().collect();
        // Another page may have sent the browser here.
        if query.get("state") != Some(&self.state) {
            return None;
        }
        if let Some(error) = query.get("error") {
            let about = query.get("error_description").unwrap_or(error);
            return Some(Err(anyhow!("the server said: {about}")));
        }
        Some(Ok(url))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncReadExt as _;

    /// A server that keeps its tools behind a sign-in, and is its own sign-in server.
    async fn serve(listener: TcpListener, seen: UnboundedSender<String>) {
        let base = format!("http://{}", listener.local_addr().unwrap());
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut bytes = vec![0; 65536];
            let mut len = 0;
            let (head, body) = loop {
                len += stream.read(&mut bytes[len..]).await.unwrap();
                let text = String::from_utf8_lossy(&bytes[..len]).into_owned();
                let Some((head, body)) = text.split_once("\r\n\r\n") else {
                    continue;
                };
                let lower = head.to_lowercase();
                let size = lower.split("content-length: ").nth(1);
                let size = size.map_or(0, |s| s.lines().next().unwrap().parse().unwrap());
                if body.len() >= size {
                    break (head.to_owned(), body.to_owned());
                }
            };
            assert!(head.to_lowercase().contains("user-agent: debil/"), "{head}");
            let path = head.split(' ').nth(1).unwrap();
            let (status, extra, answer) = match path {
                "/mcp" => (
                    "401 Unauthorized",
                    format!(
                        "WWW-Authenticate: Bearer resource_metadata=\"{base}/about\", scope=\"tools\"\r\n"
                    ),
                    json!({}),
                ),
                "/about" => (
                    "200 OK",
                    String::new(),
                    json!({ "resource": format!("{base}/mcp"),
                    "authorization_servers": [format!("{base}/login")] }),
                ),
                "/.well-known/oauth-authorization-server/login" => (
                    "200 OK",
                    String::new(),
                    json!({
                    "issuer": format!("{base}/login"), "authorization_endpoint": format!("{base}/page"),
                    "token_endpoint": format!("{base}/token"), "response_types_supported": ["code"], "registration_endpoint": format!("{base}/register"),
                    "code_challenge_methods_supported": ["S256"] }),
                ),
                "/register" => (
                    "201 Created",
                    String::new(),
                    json!({ "client_id": "me", "redirect_uris": [] }),
                ),
                "/token" => {
                    let renewed = body.contains("grant_type=refresh_token");
                    seen.send(body).unwrap();
                    let access = if renewed { "second" } else { "first" };
                    (
                        "200 OK",
                        String::new(),
                        json!({ "access_token": access, "token_type": "bearer", "refresh_token": "again", "expires_in": 60 }),
                    )
                }
                _ => ("404 Not Found", String::new(), json!({})),
            };
            let answer = answer.to_string();
            let page = format!(
                "HTTP/1.1 {status}\r\n{extra}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}",
                answer.len()
            );
            stream.write_all(page.as_bytes()).await.unwrap();
        }
    }

    #[tokio::test]
    async fn signs_in_and_renews() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server = format!("http://{}/mcp", listener.local_addr().unwrap());
        let (tx, mut seen) = unbounded_channel();
        tokio::spawn(serve(listener, tx));

        let pending = begin(&server, &Client::default()).await.unwrap();
        let page = Url::parse(&pending.page).unwrap();
        let query: HashMap<_, _> = page.query_pairs().into_owned().collect();
        assert_eq!(query["client_id"], "me");
        assert_eq!(query["resource"], server);
        assert_eq!(query["scope"], "tools");
        let (back, state) = (query["redirect_uri"].clone(), query["state"].clone());
        let browser = tokio::spawn(async move {
            let open = |query: String| reqwest::get(format!("{back}?{query}"));
            // Not the answer to our question.
            let wrong = open("code=evil&state=other".into()).await.unwrap();
            assert_eq!(wrong.status(), 404);
            let good = open(format!("code=c0de&state={state}")).await.unwrap();
            let length = good.content_length().unwrap() as usize;
            assert_eq!(good.text().await.unwrap().len(), length);
        });
        let login = pending.finish().await.unwrap();
        browser.await.unwrap();
        let sent = seen.recv().await.unwrap();
        assert!(sent.contains("code=c0de") && sent.contains("code_verifier="));

        let (logins, mut changed) = Logins::new();
        logins.set(&server, login);
        assert_eq!(logins.access(&server).unwrap(), "first");
        // It ends within the next two minutes.
        logins.renew(&server, &Client::default()).await.unwrap();
        assert_eq!(logins.header(&server).unwrap(), "Bearer second");
        assert_eq!(changed.recv().await.unwrap().0, server);
        assert!(seen.recv().await.unwrap().contains("refresh_token=again"));
    }

    #[test]
    fn addresses_must_be_safe() {
        assert!(checked("https://a.example/x", "page").is_ok());
        assert!(checked("http://127.0.0.1:1/x", "page").is_ok());
        assert!(checked("http://a.example/x", "page").is_err());
        assert!(checked("file:///etc/passwd", "page").is_err());
        assert_eq!(
            lent("key".into())
                .token_response
                .unwrap()
                .access_token()
                .secret(),
            "key"
        );
    }
}
