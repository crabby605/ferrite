use super::write_address;
use std::net::SocketAddr;

#[derive(Default)]
pub(super) struct Connection {
    accepted: Option<Vec<u8>>,
    established: bool,
    sequence: u32,
}

impl Connection {
    pub(super) fn receive(
        &mut self,
        packet: &[u8],
        peer: SocketAddr,
        guid: u64,
        timestamp: u64,
        mut send: impl FnMut(&[u8]),
    ) {
        let Some((header, frames)) = packet.split_at_checked(4) else {
            return;
        };
        if header[0] & 0xe0 != 0x80 || frames.is_empty() {
            return;
        }
        // Validate the entire datagram before acknowledging or acting on any frame.
        let mut remaining = frames;
        while !remaining.is_empty() {
            if read_frame(&mut remaining).is_none() {
                return;
            }
        }
        send(&[0xc0, 0, 1, 1, header[1], header[2], header[3]]);
        let mut remaining = frames;
        while let Some(payload) = read_frame(&mut remaining) {
            match payload {
                [0x09, body @ ..]
                    if body.len() == 17
                        && body[..8] == guid.to_be_bytes()
                        && body[16] == 0
                        && !self.established =>
                {
                    if self.accepted.is_none() {
                        let mut response = vec![0x10];
                        write_address(&mut response, peer);
                        response.extend_from_slice(&0_u16.to_be_bytes());
                        for _ in 0..20 {
                            write_address(&mut response, SocketAddr::from(([0, 0, 0, 0], 0)));
                        }
                        response.extend_from_slice(&body[8..16]);
                        response.extend_from_slice(&timestamp.to_be_bytes());
                        let packet = self.frame(&response, true);
                        self.accepted = Some(packet);
                    }
                    if let Some(response) = &self.accepted {
                        send(response);
                    }
                }
                [0x13, body @ ..] if self.accepted.is_some() && body.len() >= 23 => {
                    self.established = true;
                }
                [0x00, ping @ ..] if self.established && ping.len() == 8 => {
                    let mut pong = [0; 17];
                    pong[0] = 0x03;
                    pong[1..9].copy_from_slice(ping);
                    pong[9..].copy_from_slice(&timestamp.to_be_bytes());
                    send(&self.frame(&pong, false));
                }
                _ => {}
            }
        }
    }

    fn frame(&mut self, payload: &[u8], reliable: bool) -> Vec<u8> {
        let mut frame = Vec::with_capacity(14 + payload.len());
        frame.push(0x84);
        frame.extend_from_slice(&self.sequence.to_le_bytes()[..3]);
        self.sequence = self.sequence.wrapping_add(1);
        frame.push(if reliable { 0x60 } else { 0 });
        frame.extend_from_slice(&((payload.len() * 8) as u16).to_be_bytes());
        if reliable {
            frame.extend_from_slice(&[0; 7]); // reliable index, order index, channel
        }
        frame.extend_from_slice(payload);
        frame
    }
}

pub(super) fn is_frame_set(packet: &[u8]) -> bool {
    packet.first().is_some_and(|id| id & 0xe0 == 0x80)
}

fn read_frame<'a>(remaining: &mut &'a [u8]) -> Option<&'a [u8]> {
    let (header, rest) = remaining.split_at_checked(3)?;
    // Initial control packets use unsplit, byte-aligned payloads.
    if header[0] & 0x10 != 0 {
        return None;
    }
    let bits = usize::from(u16::from_be_bytes([header[1], header[2]]));
    if bits == 0 || bits % 8 != 0 {
        return None;
    }
    let metadata = match header[0] >> 5 {
        0 | 5 => 0,
        1 => 7,
        2 | 6 => 3,
        3 | 7 => 7,
        4 => 10,
        _ => unreachable!(),
    };
    let (_, rest) = rest.split_at_checked(metadata)?;
    let (payload, tail) = rest.split_at_checked(bits / 8)?;
    *remaining = tail;
    Some(payload)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connection_control_exchanges_ack_accept_and_pong() {
        let mut client = Connection::default();
        let mut server = Connection::default();
        let peer = SocketAddr::from(([127, 0, 0, 1], 19132));
        let mut request = vec![0x09];
        request.extend_from_slice(&42_u64.to_be_bytes());
        request.extend_from_slice(&7_u64.to_be_bytes());
        request.push(0);
        let packet = client.frame(&request, true);
        let mut responses = Vec::new();
        server.receive(&packet, peer, 42, 9, |reply| responses.push(reply.to_vec()));
        assert_eq!(responses[0], [0xc0, 0, 1, 1, 0, 0, 0]);
        let accepted = read_frame(&mut &responses[1][4..]).unwrap();
        assert_eq!(accepted[0], 0x10);
        assert_eq!(
            &accepted[accepted.len() - 16..],
            &[0, 0, 0, 0, 0, 0, 0, 7, 0, 0, 0, 0, 0, 0, 0, 9]
        );

        let mut incoming = vec![0x13];
        write_address(&mut incoming, peer);
        incoming.extend_from_slice(&accepted[accepted.len() - 16..]);
        let mut packet = client.frame(&incoming, true);
        let ping = client.frame(&[0, 0, 0, 0, 0, 0, 0, 0, 11], false);
        packet.extend_from_slice(&ping[4..]);

        let mut malformed = packet.clone();
        malformed.push(0);
        responses.clear();
        server.receive(&malformed, peer, 42, 12, |reply| {
            responses.push(reply.to_vec())
        });
        assert!(responses.is_empty());
        assert!(!server.established);

        server.receive(&packet, peer, 42, 12, |reply| {
            responses.push(reply.to_vec())
        });
        assert_eq!(responses.len(), 2);
        assert_eq!(
            read_frame(&mut &responses[1][4..]).unwrap(),
            &[3, 0, 0, 0, 0, 0, 0, 0, 11, 0, 0, 0, 0, 0, 0, 0, 12]
        );
    }
}
