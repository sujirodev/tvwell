//! Finds the TVs on the network: asks by mDNS who is a TV remote service or a Cast device, then keeps those that a
//! remote can control. A TV may answer to one of the two names only.
use crate::line::{self, Line};
use crate::settings::{self, Tv};
use crate::tv::{self, Command, Link};
use crate::identity;
use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddr, ToSocketAddrs, UdpSocket};
use std::os::windows::io::AsRawSocket;
use std::time::{Duration, Instant};
use windows::Win32::Networking::WinSock::{IP_MULTICAST_IF, IPPROTO_IP, SOCKET, setsockopt};

const SERVICES: [&str; 2] = ["_androidtvremote2._tcp.local", "_googlecast._tcp.local"];
const LISTEN: Duration = Duration::from_millis(2500);

/// Looks for TVs on another thread; what it finds goes to `tv::State::found`.
pub fn start() {
    let mut running = false;
    tv::update(|s| running = std::mem::replace(&mut s.searching, true));
    if running {
        return;
    }
    std::thread::spawn(|| {
        if let Ok(me) = identity::load() {
            let me = &me;
            std::thread::scope(|all| {
                // the known ones need no answer to be found
                let saved = settings::get();
                for tv in saved.tvs.iter().map(|t| (t.address, None)).chain(saved.addresses.iter().map(|a| (*a, None))) {
                    all.spawn(move || look(me, tv.0, tv.1));
                }
                for (address, name) in ask() {
                    all.spawn(move || look(me, address, Some(name)));
                }
            });
        }
        tv::update(|s| s.searching = false);
    });
}

/// Adds what is at this address to the list, if it is a TV.
fn look(me: &schannel::cert_context::CertContext, address: Ipv4Addr, name: Option<String>) {
    let Ok(line) = Line::open(Some(me), address, line::PAIRING, Duration::from_secs(3)) else { return };
    let id = line.fingerprint();
    drop(line);
    let known = settings::get().tvs.into_iter().find(|t| t.id == id);
    let name = name.or_else(|| known.as_ref().map(|t| t.name.clone()));
    let tv = Tv { name: name.clone().unwrap_or_else(|| address.to_string()), address, id };
    if known.as_ref().is_some_and(|k| *k != tv) {
        settings::change(|s| s.tvs.iter_mut().filter(|t| t.id == tv.id).for_each(|t| *t = tv.clone()));
        settings::save();
    }
    let mut back = false;
    tv::update(|s| {
        match s.found.iter_mut().find(|t| t.id == tv.id) {
            Some(old) if name.is_some() => *old = tv.clone(),
            Some(_) => {}
            None => s.found.push(tv.clone()),
        }
        if let Some(current) = s.tv.as_mut().filter(|t| t.id == tv.id) {
            back = current.address != tv.address && matches!(s.link, Link::Failed(_));
            *current = tv.clone();
        }
    });
    if back && tv::IN_USE.load(std::sync::atomic::Ordering::Relaxed) {
        tv::send(Command::Wake);
    }
}

/// Every device that answers, with its name.
fn ask() -> HashMap<Ipv4Addr, String> {
    let host = std::env::var("COMPUTERNAME").unwrap_or_default();
    let mine = (host.as_str(), 0).to_socket_addrs().into_iter().flatten().filter_map(|a| match a {
        SocketAddr::V4(a) => Some(*a.ip()),
        SocketAddr::V6(_) => None,
    });
    // each network needs its own question
    let sockets: Vec<UdpSocket> = mine.filter_map(|ip| socket(ip).ok()).collect();
    let mut found = HashMap::new();
    let start = Instant::now();
    let mut asked = 0;
    let mut data = [0; 9000];
    while start.elapsed() < LISTEN {
        if start.elapsed() >= Duration::from_millis(900) * asked && asked < 2 {
            asked += 1; // twice: the packets can be lost
            for socket in &sockets {
                let _ = socket.send_to(&question(), ("224.0.0.251", 5353));
            }
        }
        for socket in &sockets {
            while let Ok((length, SocketAddr::V4(from))) = socket.recv_from(&mut data) {
                if let Some((name, friendly)) = answer(&data[..length]) {
                    let known = found.entry(*from.ip()).or_insert_with(|| name.clone());
                    if friendly {
                        *known = name;
                    }
                }
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    found
}

fn socket(ip: Ipv4Addr) -> std::io::Result<UdpSocket> {
    let socket = UdpSocket::bind((ip, 0))?;
    socket.set_nonblocking(true)?;
    unsafe { setsockopt(SOCKET(socket.as_raw_socket() as usize), IPPROTO_IP.0, IP_MULTICAST_IF, Some(&ip.octets())) };
    Ok(socket)
}

fn question() -> Vec<u8> {
    let mut data = vec![0, 0, 0, 0, 0, SERVICES.len() as u8, 0, 0, 0, 0, 0, 0];
    for service in SERVICES {
        for part in service.split('.') {
            data.push(part.len() as u8);
            data.extend(part.as_bytes());
        }
        data.extend([0, 0, 12, 0x80, 1]); // PTR, answered to this PC alone
    }
    data
}

/// The name in an answer about `SERVICES`, and whether it is the one the user gave the device.
fn answer(data: &[u8]) -> Option<(String, bool)> {
    let count = |at: usize| Some(u16::from_be_bytes([*data.get(at)?, *data.get(at + 1)?]) as usize);
    let mut at = 12;
    for _ in 0..count(4)? {
        at = name(data, at)?.1 + 4;
    }
    let (mut instance, mut friendly) = (None, None);
    for _ in 0..count(6)? + count(8)? + count(10)? {
        let (owner, after) = name(data, at)?;
        let (kind, length) = (count(after)?, count(after + 8)?);
        let start = after + 10;
        let body = data.get(start..start + length)?;
        if kind == 12 && SERVICES.contains(&owner.as_str()) {
            instance = name(data, start)?.0.strip_suffix(&format!(".{owner}")).map(str::to_string);
        } else if kind == 16 && owner.ends_with(SERVICES[1]) {
            let mut rest = body;
            while let Some((&size, more)) = rest.split_first() {
                let (text, more) = more.split_at_checked(size as usize)?;
                if let Some(name) = text.strip_prefix(b"fn=") {
                    friendly = Some(String::from_utf8_lossy(name).into_owned());
                }
                rest = more;
            }
        }
        at = start + length;
    }
    let clean = |name: String| name.replace(['\r', '\n'], " "); // it goes to the settings file
    friendly.map(|n| (clean(n), true)).or(instance.map(|n| (clean(n), false)))
}

/// A name in a DNS packet, and where the next thing starts.
fn name(data: &[u8], mut at: usize) -> Option<(String, usize)> {
    let mut parts = Vec::new();
    let mut end = None;
    for _ in 0..64 {
        let size = *data.get(at)? as usize;
        if size == 0 {
            return Some((parts.join("."), end.unwrap_or(at + 1)));
        }
        if size & 0xc0 == 0xc0 {
            end = end.or(Some(at + 2));
            at = (size & 0x3f) << 8 | *data.get(at + 1)? as usize;
        } else {
            parts.push(String::from_utf8_lossy(data.get(at + 1..at + 1 + size)?).into_owned());
            at += 1 + size;
        }
    }
    None // it points at itself
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packet(records: &[(&[u8], u8, &[u8])]) -> Vec<u8> {
        let mut data = vec![0, 0, 0x84, 0, 0, 0, 0, records.len() as u8, 0, 0, 0, 0];
        for (owner, kind, body) in records {
            data.extend(*owner);
            data.extend([0, *kind, 0, 1, 0, 0, 0, 9, 0, body.len() as u8]);
            data.extend(*body);
        }
        data
    }

    #[test]
    fn reads_the_names() {
        let service = b"\x0b_googlecast\x04_tcp\x05local\0";
        // the instance, whose name goes on at the service's, 12 bytes into the packet
        let instance = b"\x05TV-01\xc0\x0c";
        let cast = packet(&[(service, 12, instance), (b"\x05TV-01\xc0\x0c", 16, b"\x04id=1\x0dfn=Sala de TV")]);
        assert_eq!(answer(&cast), Some(("Sala de TV".into(), true)));
        let remote = packet(&[(b"\x11_androidtvremote2\x04_tcp\x05local\0", 12, b"\x06BRAVIA\xc0\x0c")]);
        assert_eq!(answer(&remote), Some(("BRAVIA".into(), false)));
    }

    #[test]
    fn survives_junk() {
        assert_eq!(answer(&[]), None);
        assert_eq!(name(&[0xc0, 0x00], 0), None);
        let whole = packet(&[(b"\x0b_googlecast\x04_tcp\x05local\0", 12, b"\x05TV-01\xc0\x0c")]);
        for length in 0..whole.len() {
            answer(&whole[..length]);
        }
    }
}
