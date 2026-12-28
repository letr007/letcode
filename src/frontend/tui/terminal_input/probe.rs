use super::TerminalInput;
use crate::frontend::tui::terminal_bg::{self, Rgb};
use regex::bytes::Regex;
use std::{
    io::{self, IsTerminal, Write},
    ops::Range,
    sync::LazyLock,
    time::{Duration, Instant},
};

const TIMEOUT: Duration = Duration::from_millis(50);
pub(super) const MAX_INPUT: usize = 4096;
const BACKGROUND: &[u8] = b"\x1b]11;?\x1b\\";
const CELL: &[u8] = b"\x1b[16t";
const GRAPHICS: &[u8] = b"\x1b_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\\x1b[c";

static FRAMES: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?-u)\x1b(?:",
        r"\]11;[^\x07\x1b]*(?:\x07|\x1b\\)|",
        r"_Gi=31;[^\x1b]*\x1b\\|",
        r"\[\?[0-9]+(?:;[0-9]+)*c|",
        r"\[6;[0-9]+;[0-9]+t|",
        r"\[20[01]~)",
    ))
    .unwrap()
});

pub(crate) struct TerminalProbeRequest {
    pub(crate) graphics: bool,
    pub(crate) cell_size: bool,
}

#[derive(Default)]
pub(crate) struct TerminalCapabilities {
    pub(crate) background: Option<Rgb>,
    pub(crate) cell_size: Option<(u16, u16)>,
    pub(crate) kitty: bool,
    pub(crate) sixel: bool,
}

pub(super) struct Probe {
    request: TerminalProbeRequest,
    result: TerminalCapabilities,
    kitty_replied: bool,
    da1_replied: bool,
    offset: usize,
    pasting: bool,
}

impl Probe {
    fn new(request: TerminalProbeRequest) -> Self {
        Self {
            request,
            result: TerminalCapabilities::default(),
            kitty_replied: false,
            da1_replied: false,
            offset: 0,
            pasting: false,
        }
    }

    fn query(&self) -> Vec<u8> {
        let mut bytes = BACKGROUND.to_vec();
        if self.request.cell_size {
            bytes.extend_from_slice(CELL);
        }
        if self.request.graphics {
            bytes.extend_from_slice(GRAPHICS);
        }
        bytes
    }

    pub(super) fn scan(&mut self, input: &[u8], mut consume: impl FnMut(Range<usize>)) -> bool {
        let start = self.offset;
        for frame in FRAMES.find_iter(&input[start..]) {
            self.offset = start + frame.end();
            let bytes = frame.as_bytes();
            match bytes {
                b"\x1b[200~" => {
                    self.pasting = true;
                    continue;
                }
                b"\x1b[201~" => {
                    self.pasting = false;
                    continue;
                }
                _ if self.pasting => continue,
                _ if bytes.starts_with(b"\x1b]11;") => {
                    self.result.background = terminal_bg::parse_reply(bytes);
                }
                _ if self.request.graphics && bytes.starts_with(b"\x1b_G") => {
                    self.kitty_replied = true;
                    self.result.kitty = bytes == b"\x1b_Gi=31;OK\x1b\\";
                }
                _ if self.request.graphics && bytes.starts_with(b"\x1b[?") => {
                    self.da1_replied = true;
                    let mut features = bytes[3..bytes.len() - 1].split(|&b| b == b';').skip(1);
                    self.result.sixel = features.any(|feature| feature == b"4");
                }
                _ if self.request.cell_size && bytes.starts_with(b"\x1b[6;") => {
                    self.result.cell_size = parse_cell(&bytes[4..bytes.len() - 1]);
                }
                _ => continue,
            }
            consume(start + frame.start()..self.offset);
        }
        self.result.background.is_some()
            && (!self.request.cell_size || self.result.cell_size.is_some())
            && (!self.request.graphics || (self.kitty_replied && self.da1_replied))
    }
}

fn parse_cell(payload: &[u8]) -> Option<(u16, u16)> {
    let (height, width) = std::str::from_utf8(payload).ok()?.split_once(';')?;
    let (width, height) = (width.parse().ok()?, height.parse().ok()?);
    (width > 0 && height > 0).then_some((width, height))
}

impl TerminalInput {
    pub(in crate::frontend::tui) fn probe(
        &mut self,
        request: TerminalProbeRequest,
    ) -> TerminalCapabilities {
        let mut stdout = io::stdout();
        if !stdout.is_terminal() || !io::stdin().is_terminal() {
            return TerminalCapabilities::default();
        }
        let mut probe = Probe::new(request);
        #[cfg(unix)]
        for _ in 0..MAX_INPUT {
            if !matches!(crossterm::event::poll(Duration::ZERO), Ok(true)) {
                break;
            }
            let Ok(event) = crossterm::event::read() else {
                break;
            };
            self.pending.push_back(event);
        }
        if stdout
            .write_all(&probe.query())
            .and_then(|_| stdout.flush())
            .is_ok()
        {
            let deadline = Instant::now() + TIMEOUT;
            #[cfg(unix)]
            self.read_probe(&mut probe, deadline);
            #[cfg(windows)]
            self.native.read_probe(&mut probe, deadline);
        }
        probe.result
    }

    #[cfg(unix)]
    fn replay(&mut self, bytes: &[u8]) {
        let mut parser = self.paste.take().unwrap_or_else(super::vt::Parser::new);
        self.pending.extend(parser.feed(bytes, true));
        self.pending.extend(parser.flush());
        if parser.paste_in_progress() {
            self.paste = Some(parser);
        }
    }

    #[cfg(unix)]
    pub(super) fn read_pending(&mut self, timeout: Duration) -> Option<super::Event> {
        use std::os::fd::AsRawFd;
        if self.pending.is_empty() && self.paste.is_some() {
            let mut bytes = [0; MAX_INPUT];
            let count = read_bytes(io::stdin().as_raw_fd(), &mut bytes, timeout);
            if count > 0 {
                self.replay(&bytes[..count]);
            }
        }
        self.pending.pop_front()
    }

    #[cfg(unix)]
    fn read_probe(&mut self, probe: &mut Probe, deadline: Instant) {
        use std::os::fd::AsRawFd;
        let fd = io::stdin().as_raw_fd();
        let mut bytes = [0; MAX_INPUT];
        let mut used = 0;
        let mut replies = Vec::new();
        while let Some(remaining) = deadline.checked_duration_since(Instant::now()) {
            let count = read_bytes(fd, &mut bytes[used..], remaining);
            if count == 0 {
                break;
            }
            used += count;
            if probe.scan(&bytes[..used], |range| replies.push(range)) || used == bytes.len() {
                break;
            }
        }
        let mut input = bytes[..used].to_vec();
        for range in replies.into_iter().rev() {
            input.drain(range);
        }
        if !input.is_empty() {
            self.replay(&input);
        }
    }
}

#[cfg(unix)]
fn read_bytes(fd: libc::c_int, bytes: &mut [u8], timeout: Duration) -> usize {
    let mut descriptor = libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    let ready = unsafe { libc::poll(&mut descriptor, 1, timeout.as_millis() as libc::c_int) };
    if ready <= 0 || descriptor.revents & libc::POLLIN == 0 {
        return 0;
    }
    let count = unsafe { libc::read(fd, bytes.as_mut_ptr().cast(), bytes.len()) };
    count.max(0) as usize
}

#[cfg(test)]
#[path = "../../../../tests/internal/frontend/tui/terminal_input/probe_tests.rs"]
mod tests;
