//! Programs the editor needs and can fetch: language servers and debuggers. Nothing is
//! downloaded before a person agreed to exactly this file.

use crate::config::{data_dir, find_program};
use crate::host;
use anyhow::{Context as _, Result, anyhow, bail, ensure};
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::Digest as _;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Where a program comes from. `{}` stands for this kind of computer.
enum From {
    /// The newest release of a repository on GitHub, with the names of its files by system.
    GitHub(&'static str, &'static [(&'static str, &'static str)]),
    /// A package of the npm registry that holds all it needs.
    Npm(&'static str, &'static [(&'static str, &'static str)]),
    /// A wheel for every Python.
    Python(&'static str),
    /// Go makes it here and checks its sums. The module, and the program in it.
    Go(&'static str, &'static str),
}

pub struct Program {
    pub id: &'static str,
    pub name: &'static str,
    from: From,
    /// Where it is in what was unpacked. A `*` stands for any part of a name.
    file: &'static str,
    /// It runs in this program, which has to be installed already.
    pub needs: Option<&'static str>,
}

const PROGRAMS: &[Program] = &[
    Program {
        id: "rust-analyzer",
        name: "rust-analyzer",
        from: From::GitHub(
            "rust-lang/rust-analyzer",
            &[
                ("linux-x86_64", "rust-analyzer-x86_64-unknown-linux-gnu.gz"),
                ("linux-aarch64", "rust-analyzer-aarch64-unknown-linux-gnu.gz"),
                ("macos-x86_64", "rust-analyzer-x86_64-apple-darwin.gz"),
                ("macos-aarch64", "rust-analyzer-aarch64-apple-darwin.gz"),
            ],
        ),
        file: "rust-analyzer",
        needs: None,
    },
    Program {
        id: "clangd",
        name: "clangd",
        from: From::GitHub(
            "clangd/clangd",
            &[
                ("linux-x86_64", "clangd-linux-*.zip"),
                ("macos-x86_64", "clangd-mac-*.zip"),
                ("macos-aarch64", "clangd-mac-*.zip"),
            ],
        ),
        file: "clangd_*/bin/clangd",
        needs: None,
    },
    Program {
        id: "typescript",
        name: "TypeScript",
        from: From::Npm(
            "@typescript/typescript-*",
            &[
                ("linux-x86_64", "linux-x64"),
                ("linux-aarch64", "linux-arm64"),
                ("macos-x86_64", "darwin-x64"),
                ("macos-aarch64", "darwin-arm64"),
            ],
        ),
        file: "package/lib/tsc",
        needs: None,
    },
    Program {
        id: "basedpyright",
        name: "basedpyright",
        from: From::Npm("basedpyright", &[]),
        file: "package/langserver.index.js",
        needs: Some("node"),
    },
    Program {
        id: "debugpy",
        name: "debugpy",
        from: From::Python("debugpy"),
        file: "debugpy/__init__.py",
        needs: None,
    },
    Program {
        id: "codelldb",
        name: "CodeLLDB",
        from: From::GitHub(
            "vadimcn/codelldb",
            &[
                ("linux-x86_64", "codelldb-linux-x64.vsix"),
                ("linux-aarch64", "codelldb-linux-arm64.vsix"),
                ("macos-x86_64", "codelldb-darwin-x64.vsix"),
                ("macos-aarch64", "codelldb-darwin-arm64.vsix"),
            ],
        ),
        file: "extension/adapter/codelldb",
        needs: None,
    },
    Program {
        id: "js-debug",
        name: "JavaScript debugger",
        from: From::GitHub(
            "microsoft/vscode-js-debug",
            &[
                ("linux-x86_64", "js-debug-dap-*.tar.gz"),
                ("linux-aarch64", "js-debug-dap-*.tar.gz"),
                ("macos-x86_64", "js-debug-dap-*.tar.gz"),
                ("macos-aarch64", "js-debug-dap-*.tar.gz"),
            ],
        ),
        file: "js-debug/src/dapDebugServer.js",
        needs: Some("node"),
    },
    Program {
        id: "delve",
        name: "Delve",
        from: From::Go("github.com/go-delve/delve", "cmd/dlv"),
        file: "dlv",
        needs: Some("go"),
    },
];

/// One file that can be downloaded, as a person gets to see it before.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Offer {
    pub id: String,
    pub name: String,
    pub version: String,
    /// The site and project it comes from.
    pub source: String,
    pub url: String,
    /// In bytes, if the source tells.
    pub size: Option<u64>,
    /// Such as `sha256:…` in hex or `sha512-…` in base64, if the source publishes one.
    pub checksum: Option<String>,
}

/// A program that was fetched.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Fetched {
    pub offer: Offer,
    /// Relative to the folder it is in.
    file: PathBuf,
}

const NOTE: &str = "debil.json";
/// Nothing here is larger. It keeps a broken server from filling the disk.
const LARGEST: u64 = 1_000_000_000;

fn folder() -> PathBuf {
    data_dir().join("programs")
}

pub fn program(id: &str) -> Result<&'static Program> {
    let found = PROGRAMS.iter().find(|program| program.id == id);
    found.with_context(|| format!("{id} is not a program debil can fetch"))
}

/// The program itself, if it was fetched before.
pub fn installed(id: &str) -> Option<PathBuf> {
    installed_in(&folder(), id)
}

/// The words that start what was fetched, where a folder is.
pub fn start(dir: &Path, id: &str) -> Option<Vec<String>> {
    if let Some(host) = host::of(dir) {
        return host.call("programs.start", (dir, id)).ok()?;
    }
    let file = installed(id)?.to_string_lossy().into_owned();
    Some(match program(id).ok()?.needs {
        Some(needs) => vec![needs.to_owned(), file],
        None => vec![file],
    })
}

/// The same as [`offer`], for the computer a folder is on.
pub fn offer_for(dir: &Path, id: &str) -> Result<Offer> {
    match host::of(dir) {
        Some(host) => host.call("programs.offer", (id,)),
        None => offer(id),
    }
}

/// Fetches it there. Only on this computer it tells how far it is, and can be stopped.
pub fn fetch_for(dir: &Path, offer: &Offer, tell: impl FnMut(u64) -> bool) -> Result<()> {
    match host::of(dir) {
        Some(host) => host.call::<PathBuf>("programs.fetch", (offer,)).map(drop),
        None => fetch(offer, tell).map(drop),
    }
}

fn installed_in(folder: &Path, id: &str) -> Option<PathBuf> {
    let place = folder.join(id);
    let note = std::fs::read(place.join(NOTE)).ok()?;
    let fetched: Fetched = serde_json::from_slice(&note).ok()?;
    Some(place.join(fetched.file)).filter(|file| file.is_file())
}

pub fn list() -> Vec<Fetched> {
    let notes = PROGRAMS.iter().filter_map(|program| {
        let note = std::fs::read(folder().join(program.id).join(NOTE)).ok()?;
        serde_json::from_slice(&note).ok()
    });
    notes.collect()
}

pub fn remove(id: &str) -> Result<()> {
    let place = folder().join(program(id)?.id);
    std::fs::remove_dir_all(&place).with_context(|| format!("could not delete {}", place.display()))
}

fn system() -> String {
    format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
}

fn client() -> Result<reqwest::blocking::Client> {
    Ok(reqwest::blocking::Client::builder()
        .user_agent("debil")
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(30 * 60))
        .build()?)
}

fn ask(client: &reqwest::blocking::Client, url: &str) -> Result<Value> {
    let answer = client.get(url).timeout(Duration::from_secs(30)).send();
    let host = |url: &str| url.split('/').nth(2).unwrap_or(url).to_owned();
    // What is between says the same again, with the whole address.
    let answer = answer.map_err(|error| {
        let error = anyhow::Error::from(error);
        anyhow!("{} cannot be reached: {}", host(url), error.root_cause())
    })?;
    let status = answer.status();
    if status.as_u16() == 403 || status.as_u16() == 429 {
        bail!(
            "{} takes no more questions from this address for now. Try again in an hour",
            host(url)
        );
    }
    ensure!(status.is_success(), "{} answered {status}", host(url));
    Ok(answer.json()?)
}

/// Looks up what would be downloaded.
pub fn offer(id: &str) -> Result<Offer> {
    let program = program(id)?;
    if let Some(needs) = program.needs
        && find_program(needs).is_none()
    {
        bail!("{} runs in {needs}, which is not installed", program.name);
    }
    let client = client()?;
    let system = system();
    let for_us = |files: &[(&str, &'static str)]| {
        let found = files.iter().find(|(name, _)| *name == system);
        found.map(|(_, file)| *file)
    };
    let missing = || format!("there is no {} for {system}", program.name);
    let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    let mut offer = Offer {
        id: program.id.into(),
        name: program.name.into(),
        version: String::new(),
        source: String::new(),
        url: String::new(),
        size: None,
        checksum: None,
    };
    match &program.from {
        From::GitHub(project, files) => {
            let wanted = glob::Pattern::new(for_us(files).with_context(missing)?)?;
            let url = format!("https://api.github.com/repos/{project}/releases/latest");
            let release = ask(&client, &url)?;
            let mut assets = release["assets"].as_array().into_iter().flatten();
            let asset = assets.find(|a| wanted.matches(a["name"].as_str().unwrap_or_default()));
            let asset = asset.with_context(missing)?;
            offer.version = text(&release["tag_name"]);
            offer.source = format!("github.com/{project}");
            offer.url = text(&asset["browser_download_url"]);
            offer.size = asset["size"].as_u64();
            offer.checksum = asset["digest"].as_str().map(String::from);
        }
        From::Npm(package, files) => {
            let package = match files.is_empty() {
                true => package.to_string(),
                false => package.replace('*', for_us(files).with_context(missing)?),
            };
            let path = package.replace('/', "%2F");
            let about = ask(&client, &format!("https://registry.npmjs.org/{path}/latest"))?;
            offer.version = text(&about["version"]);
            offer.source = format!("npmjs.com/package/{package}");
            offer.url = text(&about["dist"]["tarball"]);
            offer.checksum = about["dist"]["integrity"].as_str().map(String::from);
            // The registry only knows how large it is when it is unpacked.
            let head = client.head(&offer.url).timeout(Duration::from_secs(20)).send();
            let length = head.ok().and_then(|answer| {
                let length = answer.headers().get("content-length")?;
                length.to_str().ok()?.parse().ok()
            });
            offer.size = length;
        }
        From::Python(package) => {
            let about = ask(&client, &format!("https://pypi.org/pypi/{package}/json"))?;
            let mut files = about["urls"].as_array().into_iter().flatten();
            let any = |f: &&Value| {
                let name = f["filename"].as_str().unwrap_or_default();
                name.ends_with("-none-any.whl")
            };
            let file = files.find(any).with_context(missing)?;
            offer.version = text(&about["info"]["version"]);
            offer.source = format!("pypi.org/project/{package}");
            offer.url = text(&file["url"]);
            offer.size = file["size"].as_u64();
            let sum = file["digests"]["sha256"].as_str();
            offer.checksum = sum.map(|sum| format!("sha256:{sum}"));
        }
        From::Go(module, _) => {
            let about = ask(&client, &format!("https://proxy.golang.org/{module}/@latest"))?;
            offer.version = text(&about["Version"]);
            ensure!(!offer.version.is_empty(), "{}", missing());
            offer.source = (*module).into();
            offer.url = format!("https://proxy.golang.org/{module}/@v/{}.zip", offer.version);
        }
    }
    ensure!(!offer.url.is_empty(), "{}", missing());
    Ok(offer)
}

/// Checks bytes against what the source has published.
struct Check {
    wanted: Option<Vec<u8>>,
    small: sha2::Sha256,
    large: sha2::Sha512,
}

impl Check {
    fn new(checksum: Option<&str>) -> Result<Self> {
        let wanted = match checksum {
            None => None,
            Some(sum) => Some(match (sum.strip_prefix("sha256:"), sum.strip_prefix("sha512-")) {
                (Some(hex), _) => {
                    ensure!(hex.len() == 64 && hex.is_ascii(), "unknown checksum {sum}");
                    let byte = |at| u8::from_str_radix(&hex[at..at + 2], 16);
                    (0..64).step_by(2).map(byte).collect::<Result<_, _>>()?
                }
                (_, Some(text)) => base64::engine::general_purpose::STANDARD.decode(text)?,
                _ => bail!("unknown checksum {sum}"),
            }),
        };
        Ok(Self {
            wanted,
            small: Default::default(),
            large: Default::default(),
        })
    }

    fn add(&mut self, bytes: &[u8]) {
        match self.wanted.as_ref().map(Vec::len) {
            Some(64) => self.large.update(bytes),
            Some(_) => self.small.update(bytes),
            None => {}
        }
    }

    fn end(self) -> Result<()> {
        let Some(wanted) = self.wanted else {
            return Ok(());
        };
        let good = match wanted.len() {
            64 => self.large.finalize().as_slice() == wanted,
            _ => self.small.finalize().as_slice() == wanted,
        };
        ensure!(
            good,
            "the checksum of the file is not the one its source has published, so it was thrown away"
        );
        Ok(())
    }
}

/// Downloads what was agreed to. Tells how many bytes there are, and ends when that says so.
pub fn fetch(offer: &Offer, tell: impl FnMut(u64) -> bool) -> Result<PathBuf> {
    fetch_into(&folder(), offer, tell)
}

fn fetch_into(
    folder: &Path,
    offer: &Offer,
    mut tell: impl FnMut(u64) -> bool,
) -> Result<PathBuf> {
    let program = program(&offer.id)?;
    std::fs::create_dir_all(folder)?;
    // Next to the place it goes to, so that a move is enough.
    let part = tempfile::Builder::new().prefix(".part-").tempdir_in(folder)?;
    if let From::Go(module, inner) = &program.from {
        make_with_go(&format!("{module}/{inner}@{}", offer.version), part.path(), &mut tell)?;
        ensure!(tell(0), "stopped");
        return keep(folder, program, offer, part.path());
    }
    let mut answer = client()?.get(&offer.url).send()?.error_for_status()?;
    let mut check = Check::new(offer.checksum.as_deref())?;
    let archive = part.path().join("archive");
    let mut file = std::fs::File::create(&archive)?;
    let (mut buffer, mut count) = (vec![0; 128 * 1024], 0);
    loop {
        let read = answer
            .read(&mut buffer)
            .context("the download broke off. Try again")?;
        if read == 0 {
            break;
        }
        check.add(&buffer[..read]);
        file.write_all(&buffer[..read])?;
        count += read as u64;
        ensure!(count <= LARGEST, "the file is larger than any program here");
        ensure!(tell(count), "stopped");
    }
    drop(file);
    check.end()?;
    let place = part.path().join("files");
    std::fs::create_dir(&place)?;
    unpack(&offer.url, &archive, &place, program.file).context("the file cannot be unpacked")?;
    ensure!(tell(count), "stopped");
    keep(folder, program, offer, part.path())
}

fn make_with_go(what: &str, part: &Path, tell: &mut impl FnMut(u64) -> bool) -> Result<()> {
    let (place, errors) = (part.join("files"), part.join("errors"));
    std::fs::create_dir(&place)?;
    let go = find_program("go").context("Go is not installed")?;
    let mut order = std::process::Command::new(go);
    order
        .args(["install", what])
        // In a project its files could change what is made.
        .current_dir(part)
        .env("PATH", crate::config::search_path())
        .env("GOBIN", &place)
        .env("GOFLAGS", "")
        .env("GOWORK", "off")
        .env("CGO_ENABLED", "0")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::fs::File::create(&errors)?);
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut order, 0);
    let mut child = order.spawn()?;
    let guard = crate::process::GroupGuard(Some(child.id()));
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        ensure!(tell(0), "stopped");
        std::thread::sleep(Duration::from_millis(100));
    };
    drop(guard);
    let said = std::fs::read_to_string(&errors).unwrap_or_default();
    ensure!(status.success(), "Go could not make it: {}", crate::process::ends_of(said.trim(), 2000));
    Ok(())
}

/// Puts what is ready in the place of the old one.
fn keep(folder: &Path, program: &Program, offer: &Offer, part: &Path) -> Result<PathBuf> {
    let place = part.join("files");
    let pattern = place.join(program.file);
    let found = glob::glob(&pattern.to_string_lossy())?.next();
    let found = found.with_context(|| format!("{} is not in the download", program.file))??;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mut mode = found.metadata()?.permissions();
        mode.set_mode(mode.mode() | 0o755);
        std::fs::set_permissions(&found, mode)?;
    }
    let fetched = Fetched {
        offer: offer.clone(),
        file: found.strip_prefix(&place)?.to_owned(),
    };
    std::fs::write(place.join(NOTE), serde_json::to_vec_pretty(&fetched)?)?;
    let (end, old) = (folder.join(program.id), part.join("old"));
    if end.exists() {
        std::fs::rename(&end, &old)?;
    }
    if let Err(error) = std::fs::rename(&place, &end) {
        // What worked before goes on working.
        let _ = std::fs::rename(&old, &end);
        return Err(error.into());
    }
    Ok(end.join(fetched.file))
}

fn unpack(url: &str, archive: &Path, place: &Path, name: &str) -> Result<()> {
    let file = std::fs::File::open(archive)?;
    let ends = |all: &[&str]| all.iter().any(|end| url.ends_with(end));
    if ends(&[".zip", ".vsix", ".whl"]) {
        zip::ZipArchive::new(file)?.extract(place)?;
    } else if ends(&[".tar.gz", ".tgz"]) {
        // It leaves out what would go to other folders.
        tar::Archive::new(flate2::read::GzDecoder::new(file)).unpack(place)?;
    } else if ends(&[".gz"]) {
        let mut out = std::fs::File::create(place.join(name))?;
        std::io::copy(&mut flate2::read::GzDecoder::new(file), &mut out)?;
    } else {
        bail!("nobody knows how to open {url}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Gives one file to everybody who asks.
    fn site(body: Vec<u8>, cut: usize) -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let _ = stream.read(&mut [0; 4096]);
                let head = format!("HTTP/1.1 200 OK\r\ncontent-length: {}\r\n\r\n", body.len());
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&body[..body.len() - cut]);
            }
        });
        format!("http://{address}/rust-analyzer.gz")
    }

    fn sample(url: String, checksum: Option<String>) -> Offer {
        Offer {
            id: "rust-analyzer".into(),
            name: "rust-analyzer".into(),
            version: "1".into(),
            source: "here".into(),
            url,
            size: None,
            checksum,
        }
    }

    fn zipped(text: &[u8]) -> (Vec<u8>, String) {
        let mut zip = flate2::write::GzEncoder::new(Vec::new(), Default::default());
        zip.write_all(text).unwrap();
        let bytes = zip.finish().unwrap();
        let sum = sha2::Sha256::digest(&bytes);
        let sum: String = sum.iter().map(|b| format!("{b:02x}")).collect();
        (bytes, format!("sha256:{sum}"))
    }

    #[test]
    fn what_is_downloaded_is_checked_and_then_replaces_the_old_one() {
        let dir = tempfile::tempdir().unwrap();
        let (one, sum) = zipped(b"#!/bin/sh\necho one\n");
        let mut told = 0;
        let got = fetch_into(dir.path(), &sample(site(one, 0), Some(sum)), |n| {
            told = n;
            true
        });
        let got = got.unwrap();
        assert!(told > 0 && installed_in(dir.path(), "rust-analyzer") == Some(got.clone()));
        let run = || {
            let output = std::process::Command::new(&got).output().unwrap();
            String::from_utf8(output.stdout).unwrap()
        };
        assert_eq!(run(), "one\n");

        let (two, good) = zipped(b"#!/bin/sh\necho two\n");
        let bad = zipped(b"other").1;
        let error = fetch_into(dir.path(), &sample(site(two.clone(), 0), Some(bad)), |_| true);
        assert!(format!("{:#}", error.unwrap_err()).contains("checksum"));
        let error = fetch_into(dir.path(), &sample(site(two.clone(), 3), Some(good.clone())), |_| true);
        assert!(format!("{:#}", error.unwrap_err()).contains("broke off"));
        let error = fetch_into(dir.path(), &sample(site(two.clone(), 0), Some(good.clone())), |_| false);
        assert!(error.unwrap_err().to_string().contains("stopped"));
        let mut size = 0;
        let late = |n| std::mem::replace(&mut size, n) != n;
        let error = fetch_into(dir.path(), &sample(site(two.clone(), 0), Some(good.clone())), late);
        assert!(error.unwrap_err().to_string().contains("stopped"), "while it was unpacked");
        assert_eq!(run(), "one\n", "the old one is still there");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1, "nothing is left over");

        fetch_into(dir.path(), &sample(site(two, 0), Some(good)), |_| true).unwrap();
        assert_eq!(run(), "two\n");
    }

    #[test]
    #[ignore = "asks the real sources"]
    fn every_program_is_offered_with_a_checksum() {
        for program in PROGRAMS {
            if program.needs.is_some_and(|needs| find_program(needs).is_none()) {
                continue;
            }
            let offer = offer(program.id).unwrap();
            println!("{offer:?}");
            assert!(offer.checksum.is_some() && offer.size.is_some(), "{offer:?}");
        }
    }

    #[test]
    #[ignore = "downloads about 230 MB"]
    fn every_program_can_be_fetched() {
        let dir = tempfile::tempdir().unwrap();
        std::thread::scope(|scope| {
            for program in PROGRAMS {
                if program.needs.is_some_and(|needs| find_program(needs).is_none()) {
                    continue;
                }
                let dir = dir.path();
                scope.spawn(move || {
                    let got = fetch_into(dir, &offer(program.id).unwrap(), |_| true).unwrap();
                    println!("{}", got.display());
                });
            }
        });
    }
}
