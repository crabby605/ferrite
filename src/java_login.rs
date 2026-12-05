use std::io::{self, Read, Write};

use crate::{invalid_packet, read_packet, read_varint, write_packet, write_varint};

const PROTOCOL: u32 = 769;
const CORE_PACK: [&str; 3] = ["minecraft", "core", "1.21.4"];
const WORLD_UNAVAILABLE: &str = "Ferrite world entry is still in development.";

pub(super) fn exchange(
    stream: &mut (impl Read + Write),
    protocol: u32,
    development_login: bool,
) -> io::Result<()> {
    // Consume Login Start before replying, so the client has sent its first login packet.
    let start = read_packet(stream, 34)?;
    if protocol != PROTOCOL {
        return login_disconnect(
            stream,
            r#"{"text":"Ferrite development login requires Java 1.21.4."}"#,
        );
    }
    if !development_login {
        return login_disconnect(
            stream,
            r#"{"text":"Ferrite development login is available on loopback only."}"#,
        );
    }

    let mut fields = start.as_slice();
    if read_varint(&mut fields)? != 0 {
        return Err(invalid_packet());
    }
    let username_len = read_varint(&mut fields)? as usize;
    let (username, uuid) = fields
        .split_at_checked(username_len)
        .ok_or_else(invalid_packet)?;
    if !(1..=16).contains(&username.len())
        || !username
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
        || uuid.len() != 16
    {
        return Err(invalid_packet());
    }

    // This profile comes from the client and is only used for local protocol testing.
    let mut success = vec![0x02];
    success.extend_from_slice(uuid);
    write_varint(&mut success, username_len as u32);
    success.extend_from_slice(username);
    success.push(0); // profile properties
    write_packet(stream, &success)?;
    if read_packet(stream, 1)? != [0x03] {
        return Err(invalid_packet());
    }

    negotiate_configuration(stream)
}

fn negotiate_configuration(stream: &mut (impl Read + Write)) -> io::Result<()> {
    let mut offer = vec![0x0e, 1];
    for field in CORE_PACK {
        write_string(&mut offer, field);
    }
    write_packet(stream, &offer)?;

    // Vanilla can send client settings and its brand before acknowledging the offer.
    for _ in 0..16 {
        let packet = read_packet(stream, 4096)?;
        let mut fields = packet.as_slice();
        match read_varint(&mut fields)? {
            0x00 | 0x02 => continue,
            0x07 if fields == &offer[1..] || fields == [0] => {
                let mut disconnect = vec![0x02, 0x08]; // packet ID, anonymous NBT string
                disconnect.extend_from_slice(&(WORLD_UNAVAILABLE.len() as u16).to_be_bytes());
                disconnect.extend_from_slice(WORLD_UNAVAILABLE.as_bytes());
                return write_packet(stream, &disconnect);
            }
            _ => return Err(invalid_packet()),
        }
    }
    Err(invalid_packet())
}

fn login_disconnect(stream: &mut impl Write, reason: &str) -> io::Result<()> {
    let mut body = vec![0x00];
    write_string(&mut body, reason);
    write_packet(stream, &body)
}

fn write_string(output: &mut Vec<u8>, value: &str) {
    write_varint(output, value.len() as u32);
    output.extend_from_slice(value.as_bytes());
}
