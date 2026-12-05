mod bedrock;
mod java_login;

use std::io::{self, Read, Write};
use std::net::{TcpListener, TcpStream, UdpSocket};
use std::sync::mpsc::sync_channel;
use std::time::{Duration, Instant};

const STATUS: &str = r#"{"version":{"name":"Ferrite development","protocol":769},"players":{"max":0,"online":0},"description":{"text":"Ferrite protocol development server"}}"#;
const SESSION_TIMEOUT: Duration = Duration::from_secs(3);

fn main() -> io::Result<()> {
    let mut args = std::env::args().skip(1);
    let java_address = args.next().unwrap_or_else(|| "127.0.0.1:25565".into());
    let bedrock_address = args.next().unwrap_or_else(|| "127.0.0.1:19132".into());
    if args.next().is_some() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "usage: ferrite [java-bind-address] [bedrock-bind-address]",
        ));
    }

    let java = TcpListener::bind(&java_address)?;
    let bedrock = UdpSocket::bind(&bedrock_address)?;
    let discovery = bedrock::Discovery::new(bedrock.local_addr()?);
    eprintln!("Ferrite Java status listening on {}", java.local_addr()?);
    eprintln!(
        "Ferrite Bedrock discovery listening on {}",
        bedrock.local_addr()?
    );

    let (sender, receiver) = std::sync::mpsc::channel();
    let java_sender = sender.clone();
    std::thread::Builder::new()
        .name("java-listener".into())
        .spawn(move || {
            let _ = java_sender.send(serve_java(java));
        })?;
    std::thread::Builder::new()
        .name("bedrock-listener".into())
        .spawn(move || {
            let _ = sender.send(discovery.serve(bedrock));
        })?;
    receiver.recv().map_err(io::Error::other)?
}

fn serve_java(listener: TcpListener) -> io::Result<()> {
    let (sender, receiver) = sync_channel::<TcpStream>(16);
    let receiver = std::sync::Mutex::new(receiver);
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                loop {
                    let next = receiver.lock().unwrap().recv();
                    let Ok(mut stream) = next else { break };
                    let _ = serve_java_connection(&mut stream);
                }
            });
        }
        let result = loop {
            match listener.accept() {
                Ok((stream, _)) => {
                    let _ = sender.try_send(stream);
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => break Err(error),
            }
        };
        drop(sender);
        result
    })
}

fn serve_java_connection(stream: &mut TcpStream) -> io::Result<()> {
    let deadline = Instant::now() + SESSION_TIMEOUT;
    stream.set_write_timeout(Some(SESSION_TIMEOUT))?;
    let development_login =
        stream.peer_addr()?.ip().is_loopback() && stream.local_addr()?.ip().is_loopback();
    exchange_java(&mut DeadlineStream { stream, deadline }, development_login)
}

fn exchange_java(input: &mut (impl Read + Write), development_login: bool) -> io::Result<()> {
    let handshake = read_packet(input, 1024)?;
    let mut fields = handshake.as_slice();
    if read_varint(&mut fields)? != 0 {
        return Err(invalid_packet());
    }
    let protocol = read_varint(&mut fields)?;
    let host_length = read_varint(&mut fields)? as usize;
    let (_, remaining) = fields
        .split_at_checked(host_length)
        .ok_or_else(invalid_packet)?;
    let (_, mut state) = remaining.split_at_checked(2).ok_or_else(invalid_packet)?;
    let intention = read_varint(&mut state)?;
    if !state.is_empty() {
        return Err(invalid_packet());
    }
    match intention {
        1 => exchange_status(input),
        2 => java_login::exchange(input, protocol, development_login),
        _ => Err(invalid_packet()),
    }
}

fn exchange_status(input: &mut (impl Read + Write)) -> io::Result<()> {
    if read_packet(input, 1)? != [0] {
        return Err(invalid_packet());
    }

    let mut body = vec![0];
    write_varint(&mut body, STATUS.len() as u32);
    body.extend_from_slice(STATUS.as_bytes());
    write_packet(input, &body)?;

    let ping = read_packet(input, 9)?;
    if ping.len() != 9 || ping[0] != 1 {
        return Err(invalid_packet());
    }
    write_packet(input, &ping)
}

struct DeadlineStream<'a> {
    stream: &'a mut TcpStream,
    deadline: Instant,
}

impl Read for DeadlineStream<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let remaining = self.deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        self.stream.set_read_timeout(Some(remaining))?;
        self.stream.read(buffer)
    }
}

fn read_varint(reader: &mut impl Read) -> io::Result<u32> {
    let mut result = 0;
    for index in 0..5 {
        let mut byte = [0];
        reader.read_exact(&mut byte)?;
        let byte = byte[0];
        if index == 4 && byte > 0x0f {
            return Err(invalid_packet());
        }
        result |= u32::from(byte & 0x7f) << (7 * index);
        if byte & 0x80 == 0 {
            return Ok(result);
        }
    }
    Err(invalid_packet())
}

fn write_varint(output: &mut Vec<u8>, mut value: u32) {
    while value >= 128 {
        output.push((value as u8 & 0x7f) | 0x80);
        value >>= 7;
    }
    output.push(value as u8);
}

fn read_packet(reader: &mut impl Read, max: usize) -> io::Result<Vec<u8>> {
    let length = read_varint(reader)? as usize;
    if length == 0 || length > max {
        return Err(invalid_packet());
    }
    let mut packet = vec![0; length];
    reader.read_exact(&mut packet)?;
    Ok(packet)
}

fn write_packet(stream: &mut impl Write, body: &[u8]) -> io::Result<()> {
    let mut frame = Vec::with_capacity(5 + body.len());
    write_varint(&mut frame, body.len() as u32);
    frame.extend_from_slice(body);
    stream.write_all(&frame)
}

fn invalid_packet() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid Java status packet")
}

impl Write for DeadlineStream<'_> {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.stream.write(buffer)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Client<'a> {
        requests: &'a [u8],
        responses: Vec<u8>,
    }

    impl Read for Client<'_> {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            self.requests.read(buffer)
        }
    }

    impl Write for Client<'_> {
        fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
            self.responses.write(buffer)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn java_status_round_trip() {
        // Protocol 769, localhost, port 25565, status state, status request, ping.
        let mut client = Client {
            requests: b"\x10\x00\x81\x06\x09localhost\x63\xdd\x01\x01\x00\x09\x01\x01\x02\x03\x04\x05\x06\x07\x08",
            responses: Vec::new(),
        };
        exchange_java(&mut client, true).unwrap();
        let mut responses = client.responses.as_slice();
        let status = read_packet(&mut responses, 1024).unwrap();
        let mut fields = status.as_slice();
        assert_eq!(read_varint(&mut fields).unwrap(), 0);
        assert_eq!(read_varint(&mut fields).unwrap() as usize, fields.len());
        assert_eq!(fields, STATUS.as_bytes());
        assert_eq!(responses, b"\x09\x01\x01\x02\x03\x04\x05\x06\x07\x08");
    }

    #[test]
    fn java_login_enters_configuration_on_loopback() {
        let mut client = Client {
            requests: b"\x10\x00\x81\x06\x09localhost\x63\xdd\x02\x15\x00\x03Bob0123456789abcdef\x01\x03\x02\x07\x00",
            responses: Vec::new(),
        };
        exchange_java(&mut client, true).unwrap();
        let mut output = client.responses.as_slice();
        assert_eq!(
            read_packet(&mut output, 64).unwrap(),
            b"\x020123456789abcdef\x03Bob\x00"
        );
        assert_eq!(
            read_packet(&mut output, 64).unwrap(),
            b"\x0e\x01\x09minecraft\x04core\x061.21.4"
        );
        let disconnect = read_packet(&mut output, 128).unwrap();
        assert_eq!(&disconnect[..4], &[2, 8, 0, (disconnect.len() - 4) as u8]);
        assert_eq!(
            &disconnect[4..],
            b"Ferrite world entry is still in development."
        );
        assert!(output.is_empty());
    }

    #[test]
    fn java_login_refuses_remote_development_profiles() {
        let mut client = Client {
            requests: b"\x10\x00\x81\x06\x09localhost\x63\xdd\x02\x15\x00\x03Bob0123456789abcdef",
            responses: Vec::new(),
        };
        exchange_java(&mut client, false).unwrap();
        let mut output = client.responses.as_slice();
        let disconnect = read_packet(&mut output, 128).unwrap();
        assert_eq!(disconnect[0], 0);
        assert!(
            std::str::from_utf8(&disconnect[2..])
                .unwrap()
                .contains("loopback only")
        );
        assert!(output.is_empty());
    }

    #[test]
    fn rejects_oversized_handshake_before_reading_body() {
        let mut client = Client {
            requests: &[0x81, 0x08],
            responses: Vec::new(),
        };
        let error = exchange_java(&mut client, true).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert!(client.responses.is_empty());
    }
}
