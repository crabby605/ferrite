mod connected;

use std::collections::HashMap;
use std::hash::{BuildHasher, RandomState};
use std::io;
use std::net::{SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

const MAGIC: [u8; 16] = [
    0x00, 0xff, 0xff, 0x00, 0xfe, 0xfe, 0xfe, 0xfe, 0xfd, 0xfd, 0xfd, 0xfd, 0x12, 0x34, 0x56, 0x78,
];
const RAKNET_VERSION: u8 = 11;
const MIN_MTU: u16 = 576;
const MAX_MTU: u16 = 1492;
const MAX_PENDING: usize = 64;
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
const PING_LENGTH: usize = 33;
const TIMESTAMP: std::ops::Range<usize> = 1..9;

pub(super) struct Discovery {
    pong: Vec<u8>,
    guid: u64,
    loopback: bool,
    handshake: Vec<u8>,
    pending: HashMap<SocketAddr, PendingHandshake>,
}

struct PendingHandshake {
    expires: Instant,
    mtu: u16,
    client_guid: Option<u64>,
    connection: connected::Connection,
}

impl Discovery {
    pub(super) fn new(address: SocketAddr) -> Self {
        Self::with_guid(address, RandomState::new().hash_one(address))
    }

    fn with_guid(address: SocketAddr, guid: u64) -> Self {
        let (ipv4, ipv6) = if address.is_ipv4() {
            (address.port(), 0)
        } else {
            (0, address.port())
        };
        // Report zero capacity because Ferrite cannot accept Bedrock sessions yet.
        let status = format!(
            "MCPE;Ferrite protocol development server;766;1.21.50;0;0;{guid};Ferrite;Survival;1;{ipv4};{ipv6};"
        );
        let mut pong = Vec::with_capacity(35 + status.len());
        pong.push(0x1c);
        pong.extend_from_slice(&[0; 8]);
        pong.extend_from_slice(&guid.to_be_bytes());
        pong.extend_from_slice(&MAGIC);
        pong.extend_from_slice(&(status.len() as u16).to_be_bytes());
        pong.extend_from_slice(status.as_bytes());
        Self {
            pong,
            guid,
            loopback: address.ip().is_loopback(),
            handshake: Vec::with_capacity(55),
            pending: HashMap::new(),
        }
    }

    fn reply(&mut self, packet: &[u8]) -> Option<&[u8]> {
        if packet.len() != PING_LENGTH || packet[0] != 0x01 || packet[9..25] != MAGIC {
            return None;
        }
        self.pong[TIMESTAMP].copy_from_slice(&packet[TIMESTAMP]);
        Some(&self.pong)
    }

    fn handle(&mut self, packet: &[u8], peer: SocketAddr) -> Option<&[u8]> {
        match *packet.first()? {
            0x01 => self.reply(packet),
            0x05 | 0x07 if self.loopback && peer.ip().is_loopback() => {
                self.open_connection(packet, peer, Instant::now())
            }
            _ => None,
        }
    }

    fn open_connection(&mut self, packet: &[u8], peer: SocketAddr, now: Instant) -> Option<&[u8]> {
        if packet.get(1..17)? != MAGIC {
            return None;
        }

        self.handshake.clear();
        match packet[0] {
            0x05 => {
                let version = *packet.get(17)?;
                // RakNet reports the path MTU including IP and UDP headers.
                let overhead = if peer.is_ipv4() { 28 } else { 48 };
                let mtu = u16::try_from(packet.len() + overhead).ok()?;
                if !(MIN_MTU..=MAX_MTU).contains(&mtu) || packet[18..].iter().any(|byte| *byte != 0)
                {
                    return None;
                }
                if version == RAKNET_VERSION {
                    self.pending.retain(|_, entry| entry.expires > now);
                    if !self.pending.contains_key(&peer) && self.pending.len() >= MAX_PENDING {
                        return None;
                    }
                    self.pending.insert(
                        peer,
                        PendingHandshake {
                            expires: now + HANDSHAKE_TIMEOUT,
                            mtu,
                            client_guid: None,
                            connection: connected::Connection::default(),
                        },
                    );
                    self.handshake.push(0x06);
                    self.handshake.extend_from_slice(&MAGIC);
                    self.handshake.extend_from_slice(&self.guid.to_be_bytes());
                    self.handshake.push(0); // no RakNet security cookie
                    self.handshake.extend_from_slice(&mtu.to_be_bytes());
                } else {
                    self.handshake.extend_from_slice(&[0x19, RAKNET_VERSION]);
                    self.handshake.extend_from_slice(&MAGIC);
                    self.handshake.extend_from_slice(&self.guid.to_be_bytes());
                }
            }
            0x07 => {
                let address_length = match packet.get(17)? {
                    4 => 7,
                    6 => 29,
                    _ => return None,
                };
                let fields = packet.get(17 + address_length..)?;
                if fields.len() != 10 {
                    return None;
                }
                let mtu = u16::from_be_bytes([fields[0], fields[1]]);
                if !(MIN_MTU..=MAX_MTU).contains(&mtu) {
                    return None;
                }
                let guid = u64::from_be_bytes(fields[2..].try_into().ok()?);
                let pending = self.pending.get_mut(&peer)?;
                if pending.expires <= now || mtu > pending.mtu {
                    return None;
                }
                match pending.client_guid {
                    Some(previous) if previous != guid || pending.mtu != mtu => return None,
                    Some(_) => {}
                    None => {
                        pending.client_guid = Some(guid);
                        pending.mtu = mtu;
                    }
                }
                self.handshake.push(0x08);
                self.handshake.extend_from_slice(&MAGIC);
                self.handshake.extend_from_slice(&self.guid.to_be_bytes());
                write_address(&mut self.handshake, peer);
                self.handshake.extend_from_slice(&mtu.to_be_bytes());
                self.handshake.push(0); // encryption disabled
            }
            _ => return None,
        }
        Some(&self.handshake)
    }

    fn handle_connected(
        &mut self,
        packet: &[u8],
        peer: SocketAddr,
        now: Instant,
        timestamp: u64,
        send: impl FnMut(&[u8]),
    ) {
        let Some(pending) = self.pending.get_mut(&peer) else {
            return;
        };
        let Some(guid) = pending.client_guid else {
            return;
        };
        let overhead = if peer.is_ipv4() { 28 } else { 48 };
        if pending.expires > now && packet.len() + overhead <= usize::from(pending.mtu) {
            pending
                .connection
                .receive(packet, peer, guid, timestamp, send);
        }
    }

    pub(super) fn serve(mut self, socket: UdpSocket) -> io::Result<()> {
        let started = Instant::now();
        let mut buffer = [0; MAX_MTU as usize + 1];
        loop {
            let (length, peer) = match socket.recv_from(&mut buffer) {
                Ok(received) => received,
                // Windows can report a truncated UDP datagram as WSAEMSGSIZE.
                Err(error) if cfg!(windows) && error.raw_os_error() == Some(10040) => continue,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            };
            let packet = &buffer[..length];
            if connected::is_frame_set(packet) {
                let now = Instant::now();
                let timestamp = now.duration_since(started).as_millis() as u64;
                self.handle_connected(packet, peer, now, timestamp, |reply| {
                    let _ = socket.send_to(reply, peer);
                });
            } else if let Some(reply) = self.handle(packet, peer) {
                // A failed send to one peer must not stop discovery for others.
                let _ = socket.send_to(reply, peer);
            }
        }
    }
}

fn write_address(output: &mut Vec<u8>, address: SocketAddr) {
    match address {
        SocketAddr::V4(address) => {
            output.push(4);
            output.extend(address.ip().octets().map(|byte| !byte));
            output.extend_from_slice(&address.port().to_be_bytes());
        }
        SocketAddr::V6(address) => {
            output.push(6);
            // RakNet uses the Windows AF_INET6 value in little endian.
            output.extend_from_slice(&23_u16.to_le_bytes());
            output.extend_from_slice(&address.port().to_be_bytes());
            output.extend_from_slice(&address.flowinfo().to_be_bytes());
            output.extend_from_slice(&address.ip().octets());
            output.extend_from_slice(&address.scope_id().to_be_bytes());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ping() -> Vec<u8> {
        let mut packet = vec![1];
        packet.extend_from_slice(&123_i64.to_be_bytes());
        packet.extend_from_slice(&MAGIC);
        packet.extend_from_slice(&456_u64.to_be_bytes());
        packet
    }

    #[test]
    fn pong_echoes_timestamp_and_advertises_bound_port() {
        let mut discovery = Discovery::with_guid("127.0.0.1:23456".parse().unwrap(), 42);
        let request = ping();
        let response = discovery.reply(&request).unwrap();
        assert_eq!(response[0], 0x1c);
        assert_eq!(response[1..9], request[1..9]);
        assert_eq!(response[9..17], 42_u64.to_be_bytes());
        assert_eq!(response[17..33], MAGIC);
        let length = u16::from_be_bytes(response[33..35].try_into().unwrap());
        assert_eq!(usize::from(length), response.len() - 35);
        let status = std::str::from_utf8(&response[35..]).unwrap();
        let fields: Vec<_> = status.split(';').collect();
        assert_eq!(fields[4..7], ["0", "0", "42"]);
        assert_eq!(fields[10..12], ["23456", "0"]);
    }

    #[test]
    fn ignores_malformed_packets_and_requests_for_joinable_servers() {
        let mut discovery = Discovery::with_guid("127.0.0.1:19132".parse().unwrap(), 42);
        let mut packet = ping();
        assert!(discovery.reply(&packet[..32]).is_none());
        packet.push(0);
        assert!(discovery.reply(&packet).is_none());
        packet.pop();
        packet[0] = 2;
        assert!(discovery.reply(&packet).is_none());
        packet[0] = 1;
        packet[9] ^= 1;
        assert!(discovery.reply(&packet).is_none());
    }
    fn request_one(mtu: u16, version: u8) -> Vec<u8> {
        let mut packet = vec![0x05];
        packet.extend_from_slice(&MAGIC);
        packet.push(version);
        packet.resize(usize::from(mtu) - 28, 0);
        packet
    }

    fn request_two(mtu: u16, guid: u64) -> Vec<u8> {
        let mut packet = vec![0x07];
        packet.extend_from_slice(&MAGIC);
        write_address(&mut packet, "127.0.0.1:19132".parse().unwrap());
        packet.extend_from_slice(&mtu.to_be_bytes());
        packet.extend_from_slice(&guid.to_be_bytes());
        packet
    }

    #[test]
    fn loopback_open_handshake_validates_peer_mtu_and_retries() {
        let server = "127.0.0.1:19132".parse().unwrap();
        let peer = "127.0.0.1:12345".parse().unwrap();
        let other_peer = "127.0.0.1:12346".parse().unwrap();
        let mut discovery = Discovery::with_guid(server, 42);
        let now = Instant::now();
        let second = request_two(1200, 123);
        assert!(discovery.open_connection(&second, peer, now).is_none());

        let first = request_one(1200, RAKNET_VERSION);
        let reply = discovery.handle(&first, peer).unwrap();
        assert_eq!(reply[0], 0x06);
        assert_eq!(reply[1..17], MAGIC);
        assert_eq!(reply[17..25], 42_u64.to_be_bytes());
        assert_eq!(reply[25..], [0, 0x04, 0xb0]);

        assert!(discovery.handle(&second, other_peer).is_none());
        assert!(discovery.handle(&request_two(1201, 123), peer).is_none());
        let reply = discovery.handle(&second, peer).unwrap().to_vec();
        assert_eq!(reply[0], 0x08);
        assert_eq!(
            reply[25..],
            [4, 128, 255, 255, 254, 0x30, 0x39, 0x04, 0xb0, 0]
        );
        assert_eq!(discovery.handle(&second, peer), Some(reply.as_slice()));
        assert!(discovery.handle(&request_two(1200, 124), peer).is_none());
        assert!(
            discovery
                .open_connection(&second, peer, now + HANDSHAKE_TIMEOUT * 2)
                .is_none()
        );
    }

    #[test]
    fn rejects_unsupported_transport_and_non_loopback_peers() {
        let server = "127.0.0.1:19132".parse().unwrap();
        let peer = "127.0.0.1:12345".parse().unwrap();
        let external = "192.0.2.1:12345".parse().unwrap();
        let mut discovery = Discovery::with_guid(server, 42);
        let first = request_one(1200, RAKNET_VERSION);
        assert!(discovery.handle(&first, external).is_none());
        let reply = discovery
            .handle(&request_one(1200, RAKNET_VERSION - 1), peer)
            .unwrap();
        assert_eq!(reply[..2], [0x19, RAKNET_VERSION]);
        assert!(discovery.handle(&request_two(1200, 123), peer).is_none());
    }
}
