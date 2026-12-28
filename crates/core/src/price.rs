//! What models cost, from the public list of <https://models.dev> and from the settings.

use crate::config::{Agent, Backend};
use crate::event::Usage;
use anyhow::{Context as _, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, LazyLock, RwLock};
use std::time::{Duration, SystemTime};

const LIST: &str = "https://models.dev/api.json";
const FILE: &str = "prices.json";
/// The list as of the last release, for the first start and for computers without a network.
const BUNDLED: &str = include_str!("../data/prices.json");

/// Dollars for a million tokens.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Price {
    pub input: f64,
    pub output: f64,
    /// Input that the server still had. The same as other input if unknown.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_read: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_write: Option<f64>,
    /// Requests with more input than this cost something else as a whole.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tiers: Vec<(u64, Price)>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fast: Option<Box<Price>>,
}

/// The tokens of one request. `input` includes those that were cached.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Tokens {
    pub input: u64,
    pub cached: u64,
    pub written: u64,
    pub output: u64,
}

impl Price {
    pub fn cost(&self, tokens: Tokens, fast: bool) -> f64 {
        let price = self.fast.as_deref().filter(|_| fast).unwrap_or(self);
        let above = |tier: &&(u64, Price)| tokens.input > tier.0;
        let tier = price.tiers.iter().filter(above).max_by_key(|t| t.0);
        let price = tier.map_or(price, |(_, price)| price);
        let cached = tokens.cached.min(tokens.input);
        let written = tokens.written.min(tokens.input - cached);
        let plain = tokens.input - cached - written;
        let of = |count: u64, price: f64| count as f64 * price / 1e6;
        of(plain, price.input)
            + of(cached, price.cache_read.unwrap_or(price.input))
            + of(written, price.cache_write.unwrap_or(price.input))
            + of(tokens.output, price.output)
    }

    fn read(cost: &Value) -> Option<Self> {
        let number = |key: &str| cost[key].as_f64().filter(|n| *n >= 0.);
        let tiers = cost["tiers"].as_array().into_iter().flatten();
        Some(Self {
            input: number("input")?,
            output: number("output")?,
            cache_read: number("cache_read"),
            cache_write: number("cache_write"),
            tiers: tiers
                .filter(|t| t["tier"]["type"] == "context")
                .filter_map(|t| Some((t["tier"]["size"].as_u64()?, Self::read(t)?)))
                .collect(),
            fast: None,
        })
    }

    /// As a person writes it: input, output and perhaps cached input.
    pub fn parse(text: &str) -> Result<Self, String> {
        let numbers: Result<Vec<f64>, _> = text
            .split([',', ' ', '/'])
            .map(|n| n.trim().trim_start_matches('$'))
            .filter(|n| !n.is_empty())
            .map(str::parse)
            .collect();
        match numbers.as_deref() {
            Ok(all) if all.iter().any(|n| !n.is_finite() || *n < 0.) => {
                Err("a price cannot be negative".into())
            }
            Ok([input, output]) => Ok(Self {
                input: *input,
                output: *output,
                ..Self::default()
            }),
            Ok([input, output, cached]) => Ok(Self {
                input: *input,
                output: *output,
                cache_read: Some(*cached),
                ..Self::default()
            }),
            _ => Err("write input, output and, if you like, cached input, such as 2, 10, 0.2".into()),
        }
    }

    /// The other way round.
    pub fn text(&self) -> String {
        match self.cache_read {
            Some(cached) => format!("{}, {}, {cached}", self.input, self.output),
            None => format!("{}, {}", self.input, self.output),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Provider {
    /// Where its API is, without the scheme.
    at: Vec<String>,
    models: BTreeMap<String, Price>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Table(BTreeMap<String, Provider>);

/// Addresses the list leaves out, because these have libraries of their own.
const KNOWN: &[(&str, &[&str])] = &[
    ("anthropic", &["api.anthropic.com"]),
    ("azure", &["openai.azure.com", "services.ai.azure.com"]),
    ("cerebras", &["api.cerebras.ai"]),
    ("cohere", &["api.cohere.ai", "api.cohere.com"]),
    ("deepinfra", &["api.deepinfra.com"]),
    ("google", &["generativelanguage.googleapis.com"]),
    ("groq", &["api.groq.com"]),
    ("mistral", &["api.mistral.ai"]),
    ("openai", &["api.openai.com"]),
    ("perplexity", &["api.perplexity.ai"]),
    ("togetherai", &["api.together.xyz", "api.together.ai"]),
    ("venice", &["api.venice.ai"]),
    ("vercel", &["ai-gateway.vercel.sh"]),
    ("xai", &["api.x.ai"]),
];

fn plain(address: &str) -> String {
    let rest = address.split_once("://").map_or(address, |(_, rest)| rest);
    rest.trim_end_matches('/').to_lowercase()
}

impl Table {
    fn read(list: &Value) -> Self {
        let providers = list.as_object().into_iter().flatten();
        Self(
            providers
                .filter_map(|(id, provider)| {
                    let known = KNOWN.iter().find(|(name, _)| name == id);
                    let at: Vec<String> = match (provider["api"].as_str(), known) {
                        (_, Some((_, at))) => at.iter().map(|a| a.to_string()).collect(),
                        (Some(api), None) if !api.contains("${") => vec![plain(api)],
                        _ => return None,
                    };
                    let models = provider["models"].as_object().into_iter().flatten();
                    let models: BTreeMap<_, _> = models
                        .filter_map(|(id, model)| {
                            let mut price = Price::read(&model["cost"])?;
                            // Plans for a fixed sum are in the list with zeros.
                            if price.input == 0. && price.output == 0. {
                                return None;
                            }
                            let fast = &model["experimental"]["modes"]["fast"]["cost"];
                            price.fast = Price::read(fast).map(Box::new);
                            Some((id.clone(), price))
                        })
                        .collect();
                    (!models.is_empty()).then(|| (id.clone(), Provider { at, models }))
                })
                .collect(),
        )
    }

    /// The provider behind an address; the most exact one if several share a host.
    fn at(&self, address: &str) -> Option<&Provider> {
        let address = plain(address);
        let host = address.split(['/', ':']).next().unwrap_or_default();
        let fits = |at: &&String| {
            let below = |whole: &str| {
                whole.strip_prefix(at.as_str()).is_some_and(|rest| {
                    rest.is_empty() || rest.starts_with(['/', ':'])
                })
            };
            // Azure gives each customer a name below its own.
            below(&address) || host.strip_suffix(at.as_str()).is_some_and(|h| h.ends_with('.'))
        };
        let all = self.0.values();
        all.filter_map(|p| Some((p.at.iter().filter(fits).map(String::len).max()?, p)))
            .max_by_key(|(length, _)| *length)
            .map(|(_, p)| p)
    }
}

static TABLE: LazyLock<RwLock<Arc<Table>>> = LazyLock::new(|| {
    let table = serde_json::from_str(BUNDLED).unwrap_or_default();
    RwLock::new(Arc::new(table))
});

fn table() -> Arc<Table> {
    TABLE.read().expect("not poisoned").clone()
}

/// The same model may be named with a date, a size of its context or a folder.
fn find<'a>(models: &'a BTreeMap<String, Price>, name: &str) -> Option<&'a Price> {
    let name = name.trim();
    let name = name.strip_prefix("models/").unwrap_or(name);
    let bare = name.split_once('[').map_or(name, |(name, _)| name);
    let digits = |text: &str| text.bytes().filter(u8::is_ascii_digit).count();
    let undated = [9, 11].into_iter().find_map(|length| {
        let (rest, date) = bare.split_at_checked(bare.len().checked_sub(length)?)?;
        (date.starts_with('-') && digits(date) == 8 && date[1..].replace('-', "").len() == 8)
            .then_some(rest)
    });
    [Some(name), Some(bare), undated]
        .into_iter()
        .flatten()
        .find_map(|name| models.get(name))
}

/// Claude Code calls its models `opus` or `default` and says in words which one that is.
fn claude_name(text: &str) -> Option<String> {
    let words: Vec<&str> = text.split(|c: char| c.is_whitespace() || c == ',').collect();
    words.windows(2).find_map(|pair| {
        let family = pair[0].to_lowercase();
        let version = pair[1].trim_matches(|c: char| !c.is_ascii_digit());
        let fits = matches!(&*family, "opus" | "sonnet" | "haiku" | "fable") && !version.is_empty();
        fits.then(|| format!("claude-{family}-{}", version.replace('.', "-")))
    })
}

/// What a model costs with this agent. `about` is what the agent says about the model.
pub fn of(agent: &Agent, model: &str, about: &str) -> Option<Price> {
    let table = table();
    let listed = listed(&table, agent);
    let look = |name: &str| find(&agent.prices, name).or_else(|| find(listed?, name));
    let named = || look(&claude_name(about)?);
    match agent.backend {
        Backend::Claude => look(model).or_else(named),
        _ => look(model),
    }
    .cloned()
}

fn listed<'a>(table: &'a Table, agent: &Agent) -> Option<&'a BTreeMap<String, Price>> {
    let provider = match agent.backend {
        Backend::OpenAi => table.at(&agent.base_url),
        Backend::Codex => table.0.get("openai"),
        Backend::Claude => table.0.get("anthropic"),
        Backend::Acp => None,
    };
    provider.map(|p| &p.models)
}

/// Every price that counts for an agent, for a server whose own list may be older.
pub fn all(agent: &Agent) -> BTreeMap<String, Price> {
    let mut all = listed(&table(), agent).cloned().unwrap_or_default();
    all.extend(agent.prices.clone());
    all
}

impl Usage {
    /// Adds one request. Its price may be told by the server.
    pub fn charge(&mut self, price: Option<&Price>, tokens: Tokens, fast: bool, told: Option<f64>) {
        match (told, price) {
            (Some(cost), _) => *self.cost.get_or_insert(0.) += cost,
            (None, Some(price)) => {
                *self.cost.get_or_insert(0.) += price.cost(tokens, fast);
                self.estimated = true;
            }
            (None, None) => self.unpriced |= tokens.input + tokens.output > 0,
        }
    }
}

/// Uses the list that was fetched last, if there is one.
pub fn load(dir: &Path) {
    let file = dir.join(FILE);
    let Ok(text) = std::fs::read_to_string(&file) else {
        return;
    };
    match serde_json::from_str::<Table>(&text) {
        Ok(table) if !table.0.is_empty() => *TABLE.write().expect("not poisoned") = Arc::new(table),
        _ => log::warn!("{} cannot be read", file.display()),
    }
}

/// Whether the list is from today.
pub fn is_fresh(dir: &Path) -> bool {
    let changed = std::fs::metadata(dir.join(FILE)).and_then(|m| m.modified());
    changed.is_ok_and(|at| {
        SystemTime::now()
            .duration_since(at)
            .is_ok_and(|age| age < Duration::from_secs(24 * 60 * 60))
    })
}

/// Gets the list anew and keeps it.
pub async fn refresh(dir: &Path) -> Result<()> {
    let table = download().await?;
    let text = serde_json::to_string(&table)?;
    let file = dir.join(FILE);
    let part = dir.join(format!("{FILE}.part"));
    std::fs::write(&part, text).with_context(|| format!("writing {}", part.display()))?;
    std::fs::rename(&part, &file)?;
    *TABLE.write().expect("not poisoned") = Arc::new(table);
    Ok(())
}

async fn download() -> Result<Table> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(60))
        .build()?;
    let list: Value = client
        .get(LIST)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let table = Table::read(&list);
    anyhow::ensure!(
        ["openai", "anthropic"].iter().all(|p| table.0.contains_key(*p)),
        "{LIST} does not look like a list of prices"
    );
    Ok(table)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// `cargo test -p debil-core bundled_prices -- --ignored` before a release.
    #[tokio::test]
    #[ignore = "writes data/prices.json from the network"]
    async fn fetch_the_bundled_prices() {
        let mut table = download().await.unwrap();
        // The rest comes with the first refresh.
        let common = [
            "anthropic", "openai", "google", "mistral", "deepseek", "xai", "openrouter", "groq",
            "togetherai", "fireworks-ai", "cerebras", "moonshotai", "zai", "alibaba", "deepinfra",
            "perplexity", "cohere",
        ];
        table.0.retain(|id, _| common.contains(&id.as_str()));
        assert_eq!(table.0.len(), common.len());
        let file = concat!(env!("CARGO_MANIFEST_DIR"), "/data/prices.json");
        std::fs::write(file, serde_json::to_string(&table).unwrap()).unwrap();
    }

    fn agent(backend: Backend, base_url: &str) -> Agent {
        Agent {
            backend,
            base_url: base_url.into(),
            ..Agent::default()
        }
    }

    #[test]
    fn the_bundled_list_knows_the_usual_models() {
        let table: Table = serde_json::from_str(BUNDLED).unwrap();
        assert!(table.0["openai"].models.len() > 20);
        let api = agent(Backend::OpenAi, "https://api.openai.com/v1");
        assert!(of(&api, "gpt-4o", "").is_some());
        assert_eq!(of(&api, "gpt-4o-mini-2024-07-18", ""), of(&api, "gpt-4o-mini", ""));
        assert_eq!(of(&api, "my-own-model", ""), None);
        let claude = agent(Backend::Claude, "");
        let opus = of(&claude, "claude-opus-4-5", "").unwrap();
        assert_eq!(of(&claude, "opus[1m]", "Opus 4.5 · best for hard work").unwrap(), opus);
        assert_eq!(of(&claude, "default", "Whatever fits"), None);
        // Nobody knows what somebody else's server costs.
        assert_eq!(of(&agent(Backend::OpenAi, "http://localhost:11434/v1"), "gpt-4o", ""), None);
        assert_eq!(of(&agent(Backend::OpenAi, "https://api.openai.com.evil.org/v1"), "gpt-4o", ""), None);
    }

    #[test]
    fn own_prices_come_first() {
        let mut own = agent(Backend::OpenAi, "https://api.openai.com/v1");
        own.prices.insert("gpt-4o".into(), Price::parse("1, 2").unwrap());
        assert_eq!(of(&own, "gpt-4o", "").unwrap().output, 2.);
        assert_eq!(Price::parse("$0.5 / 2 / 0.05").unwrap().text(), "0.5, 2, 0.05");
        for bad in ["", "1", "a, b", "-1, 2", "1,2,3,4", "NaN, 1"] {
            assert!(Price::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_address_picks_the_provider() {
        let model = |input: f64| json!({ "m": { "cost": { "input": input, "output": 1 } } });
        let table = Table::read(&json!({
            "zai": { "api": "https://api.z.ai/api/paas/v4", "models": model(1.) },
            "plan": { "api": "https://api.z.ai/api/coding/paas/v4", "models": model(2.) },
            "free": { "api": "https://free.example/v1", "models": { "m": { "cost": { "input": 0, "output": 0 } } } },
            "own": { "api": "https://${NAME}.example/v1", "models": model(3.) },
            "azure": { "models": model(4.) },
        }));
        let price = |at: &str| table.at(at).map(|p| p.models["m"].input);
        assert_eq!(price("https://api.z.ai/api/paas/v4"), Some(1.));
        assert_eq!(price("https://api.z.ai/api/coding/paas/v4/"), Some(2.));
        assert_eq!(price("https://api.z.ai/api/paas/v40"), None);
        assert_eq!(price("https://somebody.openai.azure.com/openai/v1"), Some(4.));
        assert_eq!(price("https://notopenai.azure.com"), None);
        assert_eq!(price("https://free.example/v1"), None);
        assert_eq!(table.0.len(), 3);
    }

    #[test]
    fn cached_tokens_long_requests_and_fast_answers_cost_what_they_should() {
        let price = Price {
            input: 2.,
            output: 10.,
            cache_read: Some(0.2),
            tiers: vec![(1000, Price { input: 4., output: 20., ..Price::default() })],
            fast: Some(Box::new(Price { input: 20., output: 100., ..Price::default() })),
            ..Price::default()
        };
        let cost = |input, cached, output, fast| {
            let tokens = Tokens { input, cached, output, written: 0 };
            (price.cost(tokens, fast) * 1e6).round()
        };
        assert_eq!(cost(1000, 500, 10, false), 1000. + 100. + 100.);
        assert_eq!(cost(1001, 0, 1, false), 4004. + 20.);
        assert_eq!(cost(10, 0, 1, true), 300.);
        assert_eq!(cost(10, 20, 0, false), 2.);

        let mut usage = Usage::default();
        let tokens = Tokens { input: 100, output: 1, ..Tokens::default() };
        usage.charge(None, tokens, false, None);
        assert!(usage.unpriced && usage.cost.is_none());
        usage.charge(None, tokens, false, Some(0.5));
        assert_eq!((usage.cost, usage.estimated), (Some(0.5), false));
        usage.charge(Some(&price), tokens, false, None);
        assert!(usage.estimated && usage.cost.unwrap() > 0.5);
    }
}
