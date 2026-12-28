//! The emulator's own gRPC service, `emulator_controller.proto`: only the few calls and fields
//! used here, written by hand.

use anyhow::{Context as _, Result, bail, ensure};
use std::io::Cursor;
use std::sync::Arc;
use std::time::Duration;

const SERVICE: &str = "android.emulation.control.EmulatorController";
const PATIENCE: Duration = Duration::from_secs(10);
/// A 4K screen has 25 MB. More is not a picture.
const LARGEST: usize = 64 << 20;
const PNG: u64 = 0;
const RGB: u64 = 2;

#[derive(Default)]
struct Message(Vec<u8>);

impl Message {
    fn varint(&mut self, mut n: u64) {
        while n > 0x7f {
            self.0.push(n as u8 | 0x80);
            n >>= 7;
        }
        self.0.push(n as u8);
    }

    fn number(mut self, field: u64, n: u64) -> Self {
        self.varint(field << 3);
        self.varint(n);
        self
    }

    fn bytes(mut self, field: u64, data: &[u8]) -> Self {
        self.varint(field << 3 | 2);
        self.varint(data.len() as u64);
        self.0.extend_from_slice(data);
        self
    }
}

#[derive(Debug, PartialEq)]
enum Field<'a> {
    Number(u64),
    Bytes(&'a [u8]),
}

fn fields(mut data: &[u8]) -> Result<Vec<(u64, Field<'_>)>> {
    fn varint(data: &mut &[u8]) -> Result<u64> {
        let mut n = 0;
        for shift in (0..64).step_by(7) {
            let (first, rest) = data.split_first().context("the message is cut off")?;
            *data = rest;
            n |= u64::from(first & 0x7f) << shift;
            if first & 0x80 == 0 {
                return Ok(n);
            }
        }
        bail!("a number is too long")
    }
    fn take<'a>(data: &mut &'a [u8], length: u64) -> Result<&'a [u8]> {
        let length = usize::try_from(length)?;
        let (taken, rest) = data
            .split_at_checked(length)
            .context("the message is cut off")?;
        *data = rest;
        Ok(taken)
    }
    let mut found = vec![];
    while !data.is_empty() {
        let key = varint(&mut data)?;
        let value = match key & 7 {
            0 => Field::Number(varint(&mut data)?),
            1 => Field::Bytes(take(&mut data, 8)?),
            2 => {
                let length = varint(&mut data)?;
                Field::Bytes(take(&mut data, length)?)
            }
            5 => Field::Bytes(take(&mut data, 4)?),
            kind => bail!("unknown kind of field: {kind}"),
        };
        found.push((key >> 3, value));
    }
    Ok(found)
}

pub struct Frame {
    pub width: u32,
    pub height: u32,
    /// Quarter turns of the device: 0 upright, 1 landscape, 2 upside down, 3 the other landscape.
    pub rotation: u8,
    /// Three bytes for a pixel, or a PNG file if that was asked for.
    pub data: Vec<u8>,
}

fn frame(message: &[u8]) -> Result<Frame> {
    let mut frame = Frame {
        width: 0,
        height: 0,
        rotation: 0,
        data: vec![],
    };
    for (field, value) in fields(message)? {
        match (field, value) {
            (1, Field::Bytes(format)) => {
                for (field, value) in fields(format)? {
                    match (field, value) {
                        (2, Field::Bytes(rotation)) => {
                            for (field, value) in fields(rotation)? {
                                if let (1, Field::Number(turn)) = (field, value) {
                                    frame.rotation = (turn & 3) as u8;
                                }
                            }
                        }
                        (3, Field::Number(n)) => frame.width = n as u32,
                        (4, Field::Number(n)) => frame.height = n as u32,
                        _ => {}
                    }
                }
            }
            (4, Field::Bytes(data)) => frame.data = data.to_vec(),
            _ => {}
        }
    }
    Ok(frame)
}

#[derive(Debug, PartialEq)]
pub struct Status {
    pub booted: bool,
    /// The upright screen, in pixels.
    pub size: Option<(u32, u32)>,
}

fn status(message: &[u8]) -> Result<Status> {
    let (mut booted, mut width, mut height) = (false, None, None);
    for (field, value) in fields(message)? {
        match (field, value) {
            (3, Field::Number(n)) => booted = n == 1,
            (5, Field::Bytes(settings)) => {
                for (_, setting) in fields(settings)? {
                    let Field::Bytes(setting) = setting else {
                        continue;
                    };
                    if let [(1, Field::Bytes(key)), (2, Field::Bytes(value))] = fields(setting)?[..]
                    {
                        let side = || {
                            let n: u32 = std::str::from_utf8(value).ok()?.parse().ok()?;
                            (n > 0).then_some(n)
                        };
                        match key {
                            b"hw.lcd.width" => width = side(),
                            b"hw.lcd.height" => height = side(),
                            _ => {}
                        }
                    }
                }
            }
            _ => {}
        }
    }
    Ok(Status {
        booted,
        size: width.zip(height),
    })
}

#[derive(Clone)]
pub struct Client {
    requests: h2::client::SendRequest<Cursor<Vec<u8>>>,
    port: u16,
    token: Arc<str>,
}

pub struct Answers {
    body: h2::RecvStream,
    buffer: Vec<u8>,
}

fn check(headers: &http::HeaderMap) -> Result<()> {
    let word = |name: &str| headers.get(name).and_then(|v| v.to_str().ok());
    match word("grpc-status") {
        None | Some("0") => Ok(()),
        Some("16") => bail!("the emulator did not accept the token"),
        Some(code) => bail!(
            "the emulator refused this: {} (code {code})",
            word("grpc-message").unwrap_or("no reason given")
        ),
    }
}

impl Answers {
    async fn next(&mut self) -> Result<Option<Vec<u8>>> {
        loop {
            if let Some(start) = self.buffer.first_chunk::<5>() {
                ensure!(start[0] == 0, "the emulator sent something compressed");
                let length = u32::from_be_bytes([start[1], start[2], start[3], start[4]]) as usize;
                ensure!(length <= LARGEST, "the emulator sent too much at once");
                if self.buffer.len() >= 5 + length {
                    let rest = self.buffer.split_off(5 + length);
                    let mut whole = std::mem::replace(&mut self.buffer, rest);
                    whole.drain(..5);
                    return Ok(Some(whole));
                }
            }
            match self.body.data().await {
                Some(chunk) => {
                    let chunk = chunk?;
                    let _ = self.body.flow_control().release_capacity(chunk.len());
                    self.buffer.extend_from_slice(&chunk);
                }
                None => {
                    ensure!(self.buffer.is_empty(), "the emulator cut off a message");
                    if let Some(end) = self.body.trailers().await? {
                        check(&end)?;
                    }
                    return Ok(None);
                }
            }
        }
    }

    pub async fn frame(&mut self) -> Result<Option<Frame>> {
        let message = self.next().await?;
        message.as_deref().map(frame).transpose()
    }
}

async fn in_time<T>(work: impl Future<Output = Result<T>>) -> Result<T> {
    let done = tokio::time::timeout(PATIENCE, work).await;
    done.unwrap_or_else(|_| bail!("the emulator did not answer"))
}

impl Client {
    pub async fn connect(port: u16, token: &str) -> Result<Self> {
        let work = async {
            let stream = tokio::net::TcpStream::connect(("127.0.0.1", port)).await?;
            stream.set_nodelay(true)?;
            let (requests, connection) = h2::client::Builder::new()
                .initial_window_size(8 << 20)
                .initial_connection_window_size(16 << 20)
                .max_frame_size(1 << 20)
                .handshake(stream)
                .await?;
            tokio::spawn(async move {
                let _ = connection.await;
            });
            anyhow::Ok(Self {
                requests,
                port,
                token: token.into(),
            })
        };
        in_time(work).await
    }

    async fn send(&self, method: &str, message: Message) -> Result<Answers> {
        let request =
            http::Request::post(format!("http://127.0.0.1:{}/{SERVICE}/{method}", self.port))
                .version(http::Version::HTTP_2)
                .header("content-type", "application/grpc")
                .header("te", "trailers")
                .header("authorization", format!("Bearer {}", self.token))
                .body(())?;
        let mut body = vec![0];
        body.extend((message.0.len() as u32).to_be_bytes());
        body.extend(message.0);
        let mut requests = self.requests.clone().ready().await?;
        let (answer, mut stream) = requests.send_request(request, false)?;
        stream.send_data(Cursor::new(body), true)?;
        let answer = answer.await?;
        ensure!(
            answer.status() == 200,
            "the emulator answered {}",
            answer.status()
        );
        check(answer.headers())?;
        Ok(Answers {
            body: answer.into_body(),
            buffer: vec![],
        })
    }

    async fn call(&self, method: &str, message: Message) -> Result<Vec<u8>> {
        in_time(async {
            let mut answers = self.send(method, message).await?;
            let first = answers.next().await?;
            // What went wrong comes at the end.
            while answers.next().await?.is_some() {}
            Ok(first.unwrap_or_default())
        })
        .await
    }

    pub async fn status(&self) -> Result<Status> {
        status(&self.call("getStatus", Message::default()).await?)
    }

    /// A picture whenever the screen changes, no larger than this. Until Android has drawn the
    /// first one there is no answer at all, which can take minutes.
    pub async fn pictures(&self, (width, height): (u32, u32)) -> Result<Answers> {
        self.send("streamScreenshot", format(RGB, width, height))
            .await
    }

    pub async fn png(&self, side: u32) -> Result<Frame> {
        let answer = self.call("getScreenshot", format(PNG, side, side)).await?;
        let picture = frame(&answer)?;
        ensure!(!picture.data.is_empty(), "the emulator has no picture yet");
        Ok(picture)
    }

    /// A finger at a point of the upright screen. Lifts it if `down` is false.
    pub async fn touch(&self, finger: u64, (x, y): (u32, u32), down: bool) -> Result<()> {
        let touch = Message::default()
            .number(1, x.into())
            .number(2, y.into())
            .number(3, finger)
            .number(4, if down { 512 } else { 0 });
        let event = Message::default().bytes(1, &touch.0);
        self.call("sendTouch", event).await.map(drop)
    }

    /// Presses a key by its name on the web, such as `GoBack` or `Enter`.
    pub async fn key(&self, name: &str) -> Result<()> {
        const PRESS: u64 = 2;
        let event = Message::default()
            .number(2, PRESS)
            .bytes(4, name.as_bytes());
        self.call("sendKey", event).await.map(drop)
    }

    /// Only what a US keyboard has.
    pub async fn text(&self, text: &str) -> Result<()> {
        let event = Message::default().bytes(5, text.as_bytes());
        self.call("sendKey", event).await.map(drop)
    }

    pub async fn set_clipboard(&self, text: &str) -> Result<()> {
        let data = Message::default().bytes(1, text.as_bytes());
        self.call("setClipboard", data).await.map(drop)
    }
}

fn format(kind: u64, width: u32, height: u32) -> Message {
    Message::default()
        .number(1, kind)
        .number(3, width.into())
        .number(4, height.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_is_read_and_a_broken_one_is_refused() {
        let turn = Message::default().number(1, 3);
        let format = format(RGB, 300, 2).bytes(2, &turn.0);
        let image = Message::default()
            .bytes(1, &format.0)
            .bytes(4, &[7; 1800])
            .number(5, 9);
        let read = frame(&image.0).unwrap();
        assert_eq!((read.width, read.height, read.rotation), (300, 2, 3));
        assert_eq!(read.data, [7; 1800]);
        assert!(frame(&image.0[..900]).is_err());
        assert!(fields(&[0xff; 12]).is_err());
    }

    #[test]
    fn the_size_of_the_screen_is_among_the_settings() {
        let settings = [
            ("hw.lcd.height", "480"),
            ("hw.ramSize", "2G"),
            ("hw.lcd.width", "320"),
        ];
        let settings = settings
            .iter()
            .fold(Message::default(), |all, (key, value)| {
                let one = Message::default()
                    .bytes(1, key.as_bytes())
                    .bytes(2, value.as_bytes());
                all.bytes(1, &one.0)
            });
        let told = Message::default().number(3, 1).bytes(5, &settings.0);
        let expected = Status {
            booted: true,
            size: Some((320, 480)),
        };
        assert_eq!(status(&told.0).unwrap(), expected);
        assert_eq!(status(&[]).unwrap().size, None);
    }
}
