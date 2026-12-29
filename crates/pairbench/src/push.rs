use crate::wire::State;
use anyhow::{Context as _, Result, anyhow, ensure};
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use debil_core::store::now;
use ring::rand::SystemRandom;
use ring::signature::{RSA_PKCS1_SHA256, RsaKeyPair};
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::Path;
use std::time::Duration;
use tokio::sync::Mutex;

const SCOPE: &str = "https://www.googleapis.com/auth/firebase.messaging";
const HOUR: u64 = 60 * 60;

#[derive(Deserialize)]
struct Account {
    project_id: String,
    client_email: String,
    private_key: String,
    token_uri: String,
}

#[derive(Deserialize)]
struct File {
    account: Account,
    app: Value,
}

/// Wakes phones through Firebase. Only the number of the session and its state leave the host.
pub struct Push {
    /// What the app needs to get an address.
    pub app: Value,
    account: Account,
    key: RsaKeyPair,
    pass: Mutex<(String, u64)>,
    client: reqwest::Client,
}

fn private_key(pem: &str) -> Result<RsaKeyPair> {
    let lines = pem.lines().filter(|line| !line.starts_with("-----"));
    let der = STANDARD.decode(lines.collect::<String>())?;
    RsaKeyPair::from_pkcs8(&der).map_err(|error| anyhow!("the private key is wrong: {error}"))
}

fn signed(key: &RsaKeyPair, claims: &Value) -> Result<String> {
    let part = |value: &Value| URL_SAFE_NO_PAD.encode(value.to_string());
    let text = format!(
        "{}.{}",
        part(&json!({ "alg": "RS256", "typ": "JWT" })),
        part(claims)
    );
    let mut signature = vec![0; key.public().modulus_len()];
    key.sign(
        &RSA_PKCS1_SHA256,
        &SystemRandom::new(),
        text.as_bytes(),
        &mut signature,
    )
    .map_err(|_| anyhow!("it could not be signed"))?;
    Ok(format!("{text}.{}", URL_SAFE_NO_PAD.encode(signature)))
}

impl Push {
    pub fn load(path: &Path) -> Result<Option<Self>> {
        let Ok(text) = std::fs::read(path) else {
            return Ok(None);
        };
        let File { account, app } = serde_json::from_slice(&text)?;
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(20))
            .build()?;
        Ok(Some(Self {
            app,
            key: private_key(&account.private_key)?,
            account,
            pass: Mutex::default(),
            client,
        }))
    }

    async fn pass(&self) -> Result<String> {
        let mut pass = self.pass.lock().await;
        let time = now();
        if pass.1 <= time {
            let claims = json!({
                "iss": self.account.client_email, "scope": SCOPE, "aud": self.account.token_uri,
                "iat": time, "exp": time + HOUR,
            });
            let ask = json!({
                "grant_type": "urn:ietf:params:oauth:grant-type:jwt-bearer",
                "assertion": signed(&self.key, &claims)?,
            });
            let answer = self
                .client
                .post(&self.account.token_uri)
                .json(&ask)
                .send()
                .await?;
            let status = answer.status();
            let answer: Value = answer.json().await?;
            let token = answer["access_token"].as_str();
            let token = token.with_context(|| format!("Google gave no pass: {status}"))?;
            *pass = (token.to_owned(), time + HOUR - 5 * 60);
        }
        Ok(pass.0.clone())
    }

    pub async fn wake(&self, device: &str, session: &str, state: State) -> Result<()> {
        let project = &self.account.project_id;
        let url = format!("https://fcm.googleapis.com/v1/projects/{project}/messages:send");
        let message = json!({ "message": {
            "token": device,
            "data": { "session": session, "state": state },
            "android": { "priority": "HIGH", "ttl": "86400s", "collapse_key": session },
        }});
        let answer = self
            .client
            .post(url)
            .bearer_auth(self.pass().await?)
            .json(&message)
            .send()
            .await?;
        ensure!(
            answer.status().is_success(),
            "Google answered {}",
            answer.status()
        );
        Ok(())
    }
}

/// What the person has to hear of. The same as `news` in the Android client.
pub fn is_news(was: Option<State>, state: State) -> bool {
    match state {
        _ if was == Some(state) => false,
        State::Waiting => true,
        State::Failed => was.is_some(),
        State::Ready => was == Some(State::Running),
        State::Running => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pass_is_asked_for_with_what_google_can_check() {
        let made = std::process::Command::new("openssl")
            .args([
                "genpkey",
                "-algorithm",
                "RSA",
                "-pkeyopt",
                "rsa_keygen_bits:2048",
            ])
            .output();
        let Ok(made) = made else { return };
        let key = private_key(&String::from_utf8(made.stdout).unwrap()).unwrap();
        let text = signed(&key, &json!({ "iss": "me" })).unwrap();
        let (said, signature) = text.rsplit_once('.').unwrap();
        let claims = said.split_once('.').unwrap().1;
        assert_eq!(URL_SAFE_NO_PAD.decode(claims).unwrap(), br#"{"iss":"me"}"#);
        let public = ring::signature::UnparsedPublicKey::new(
            &ring::signature::RSA_PKCS1_2048_8192_SHA256,
            key.public(),
        );
        let signature = URL_SAFE_NO_PAD.decode(signature).unwrap();
        assert!(public.verify(said.as_bytes(), &signature).is_ok());
    }

    #[test]
    fn only_what_a_person_waits_for_is_news() {
        assert!(is_news(None, State::Waiting));
        assert!(is_news(Some(State::Running), State::Ready));
        assert!(is_news(Some(State::Running), State::Failed));
        assert!(!is_news(None, State::Ready));
        assert!(!is_news(None, State::Failed));
        assert!(!is_news(Some(State::Ready), State::Ready));
        assert!(!is_news(Some(State::Waiting), State::Running));
    }
}
