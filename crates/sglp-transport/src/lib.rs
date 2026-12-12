//! Internal Tokio transport shared by the client and server.
#![forbid(unsafe_code)]

use std::{io, net::SocketAddrV4, time::Duration};

use sglp_core::{ControlMessage, Dimensions, Header, MessageType, Sequence, HEADER_SIZE};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::TcpStream,
    time::{timeout, Instant},
};

pub const WRITE_TIMEOUT: Duration = Duration::from_millis(250);
pub const HEARTBEAT: Duration = Duration::from_secs(1);
pub const IDLE: Duration = Duration::from_secs(3);

pub fn invalid(error: impl std::fmt::Display) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, error.to_string())
}

pub fn loopback(endpoint: SocketAddrV4) -> io::Result<()> {
    if endpoint.ip().is_loopback() {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "IPv4 loopback endpoint required",
        ))
    }
}

pub fn configure(stream: &TcpStream) -> io::Result<()> {
    stream.set_nodelay(true)?;
    let socket = socket2::SockRef::from(stream);
    socket.set_send_buffer_size(32 * 1024)?;
    socket.set_recv_buffer_size(32 * 1024)
}

pub fn timed_out() -> io::Error {
    io::Error::new(io::ErrorKind::TimedOut, "SGLP operation timed out")
}

pub fn random_hex<const N: usize>() -> io::Result<String> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).map_err(|error| io::Error::other(error.to_string()))?;
    use std::fmt::Write;
    let mut value = String::with_capacity(N * 2);
    for byte in bytes {
        write!(value, "{byte:02x}").expect("writing to a String succeeds");
    }
    Ok(value)
}

#[derive(Default)]
pub struct Reader {
    bytes: [u8; HEADER_SIZE],
    header_len: usize,
    header: Option<Header>,
    body: Vec<u8>,
    body_len: usize,
    seq: Sequence,
    field: Option<Dimensions>,
}

impl Reader {
    pub fn set_field(&mut self, field: Option<Dimensions>) {
        self.field = field;
    }

    /// Safe to cancel between reads. Errors are terminal for this stream.
    pub async fn next<R: AsyncRead + Unpin>(
        &mut self,
        reader: &mut R,
    ) -> io::Result<(Header, &[u8])> {
        while self.header_len < HEADER_SIZE {
            self.header_len += read_nonempty(reader, &mut self.bytes[self.header_len..]).await?;
        }
        let header = if let Some(header) = self.header {
            header
        } else {
            let header = Header::decode(&self.bytes).map_err(invalid)?;
            self.seq.accept(header.sequence).map_err(invalid)?;
            if header.message_type == MessageType::LightField
                && self
                    .field
                    .is_none_or(|field| field.payload_len() != header.payload_length as usize)
            {
                return Err(invalid("unexpected directional field or payload length"));
            }
            self.body.resize(header.payload_length as usize, 0);
            self.header = Some(header);
            header
        };
        while self.body_len < self.body.len() {
            self.body_len += read_nonempty(reader, &mut self.body[self.body_len..]).await?;
        }
        self.header_len = 0;
        self.body_len = 0;
        self.header = None;
        Ok((header, &self.body))
    }
}

async fn read_nonempty(
    reader: &mut (impl AsyncRead + Unpin),
    buffer: &mut [u8],
) -> io::Result<usize> {
    let count = reader.read(buffer).await?;
    if count == 0 {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(count)
}

pub struct Writer {
    sequence: u32,
    pub last_write: Instant,
}

impl Default for Writer {
    fn default() -> Self {
        Self {
            sequence: 0,
            last_write: Instant::now(),
        }
    }
}

impl Writer {
    pub async fn frame(
        &mut self,
        writer: &mut (impl AsyncWrite + Unpin),
        kind: MessageType,
        body: &[u8],
    ) -> io::Result<()> {
        let header = Header {
            message_type: kind,
            payload_length: u32::try_from(body.len()).map_err(invalid)?,
            sequence: self.sequence,
        }
        .encode()
        .map_err(invalid)?;
        timeout(WRITE_TIMEOUT, async {
            writer.write_all(&header).await?;
            writer.write_all(body).await
        })
        .await
        .map_err(|_| timed_out())??;
        self.sequence = self.sequence.wrapping_add(1);
        self.last_write = Instant::now();
        Ok(())
    }

    pub async fn control(
        &mut self,
        writer: &mut (impl AsyncWrite + Unpin),
        message: ControlMessage,
    ) -> io::Result<()> {
        let body = message.encode_payload().map_err(invalid)?;
        self.frame(writer, message.message_type(), &body).await
    }
}
