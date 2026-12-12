use crate::{Dimensions, Error};

pub const MAGIC: [u8; 4] = *b"SGLP";
pub const VERSION: u8 = 1;
pub const HEADER_SIZE: usize = 16;
pub const MAX_PAYLOAD_BYTES: u32 = 65_536;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum MessageType {
    Hello = 1,
    Welcome = 2,
    LightField = 3,
    EventTrigger = 4,
    EventCancel = 5,
    Heartbeat = 6,
    Goodbye = 7,
    Error = 8,
    EventResult = 9,
    SourceStatus = 10,
}

impl TryFrom<u8> for MessageType {
    type Error = Error;

    fn try_from(value: u8) -> Result<Self, Error> {
        Ok(match value {
            1 => Self::Hello,
            2 => Self::Welcome,
            3 => Self::LightField,
            4 => Self::EventTrigger,
            5 => Self::EventCancel,
            6 => Self::Heartbeat,
            7 => Self::Goodbye,
            8 => Self::Error,
            9 => Self::EventResult,
            10 => Self::SourceStatus,
            _ => return Err(Error::UnknownMessage(value)),
        })
    }
}

/// A v1 header. Magic, version, and reserved flags are fixed by the codec.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Header {
    pub message_type: MessageType,
    pub payload_length: u32,
    pub sequence: u32,
}

impl Header {
    fn validate(self) -> Result<(), Error> {
        if self.payload_length > MAX_PAYLOAD_BYTES {
            return Err(Error::OversizedPayload(self.payload_length));
        }
        if matches!(
            self.message_type,
            MessageType::Heartbeat | MessageType::Goodbye
        ) && self.payload_length != 0
        {
            return Err(Error::InvalidLength);
        }
        Ok(())
    }

    pub fn decode(bytes: &[u8; HEADER_SIZE]) -> Result<Self, Error> {
        if bytes[..4] != MAGIC {
            return Err(Error::InvalidMagic);
        }
        if bytes[4] != VERSION {
            return Err(Error::UnsupportedVersion(bytes[4]));
        }
        let message_type = MessageType::try_from(bytes[5])?;
        let flags = u16::from_le_bytes([bytes[6], bytes[7]]);
        if flags != 0 {
            return Err(Error::ReservedFlags(flags));
        }
        let header = Self {
            message_type,
            payload_length: u32::from_le_bytes(bytes[8..12].try_into().unwrap()),
            sequence: u32::from_le_bytes(bytes[12..16].try_into().unwrap()),
        };
        header.validate()?;
        Ok(header)
    }

    pub fn encode(self) -> Result<[u8; HEADER_SIZE], Error> {
        self.validate()?;
        let mut bytes = [0; HEADER_SIZE];
        bytes[..4].copy_from_slice(&MAGIC);
        bytes[4] = VERSION;
        bytes[5] = self.message_type as u8;
        bytes[8..12].copy_from_slice(&self.payload_length.to_le_bytes());
        bytes[12..].copy_from_slice(&self.sequence.to_le_bytes());
        Ok(bytes)
    }
}

/// Sequence state for one direction. Start a fresh instance at each connection.
#[derive(Clone, Copy, Debug, Default)]
pub struct Sequence(u32);

impl Sequence {
    /// Resume checking at a known sequence, such as when reading a captured stream.
    pub const fn expecting(sequence: u32) -> Self {
        Self(sequence)
    }

    pub const fn expected(self) -> u32 {
        self.0
    }

    pub fn accept(&mut self, actual: u32) -> Result<(), Error> {
        if actual != self.0 {
            return Err(Error::UnexpectedSequence {
                expected: self.0,
                actual,
            });
        }
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}

pub fn encode_frame(kind: MessageType, sequence: u32, payload: &[u8]) -> Result<Vec<u8>, Error> {
    let payload_length = u32::try_from(payload.len()).map_err(|_| Error::InvalidLength)?;
    let header = Header {
        message_type: kind,
        payload_length,
        sequence,
    }
    .encode()?;
    let mut bytes = Vec::with_capacity(HEADER_SIZE + payload.len());
    bytes.extend_from_slice(&header);
    bytes.extend_from_slice(payload);
    Ok(bytes)
}

pub fn decode_frame(bytes: &[u8]) -> Result<(Header, &[u8]), Error> {
    let header = Header::decode(
        bytes
            .get(..HEADER_SIZE)
            .ok_or(Error::TruncatedFrame)?
            .try_into()
            .unwrap(),
    )?;
    let payload = &bytes[HEADER_SIZE..];
    if payload.len() != header.payload_length as usize {
        return Err(Error::InvalidLength);
    }
    Ok((header, payload))
}

/// Incremental decoder with one reusable payload buffer and no output queue.
///
/// A callback receives complete frames in wire order. The payload is borrowed
/// for the call. Use a new decoder after a framing error or reconnect.
#[derive(Default)]
pub struct FrameDecoder {
    header_bytes: [u8; HEADER_SIZE],
    header_len: usize,
    header: Option<Header>,
    body: Vec<u8>,
    sequence: Sequence,
    failed: bool,
    field_dimensions: Option<Dimensions>,
}

impl FrameDecoder {
    pub fn with_sequence(sequence: Sequence) -> Self {
        Self {
            sequence,
            ..Self::default()
        }
    }

    /// Apply a negotiated LIGHT_FIELD size before reading the next header.
    pub fn set_field_dimensions(&mut self, dimensions: Dimensions) -> Result<(), Error> {
        if self.failed {
            return Err(Error::DecoderFailed);
        }
        if self.header_len != 0 {
            return Err(Error::InvalidValue(
                "field dimensions changed during a frame",
            ));
        }
        self.field_dimensions = Some(dimensions);
        Ok(())
    }

    pub fn buffered_capacity(&self) -> usize {
        HEADER_SIZE + self.body.capacity()
    }

    pub fn feed(
        &mut self,
        mut bytes: &[u8],
        mut on_frame: impl FnMut(Header, &[u8]),
    ) -> Result<(), Error> {
        if self.failed {
            return Err(Error::DecoderFailed);
        }
        while !bytes.is_empty() {
            if self.header.is_none() {
                let count = bytes.len().min(HEADER_SIZE - self.header_len);
                self.header_bytes[self.header_len..self.header_len + count]
                    .copy_from_slice(&bytes[..count]);
                self.header_len += count;
                bytes = &bytes[count..];
                if self.header_len < HEADER_SIZE {
                    break;
                }
                let header = Header::decode(&self.header_bytes).and_then(|header| {
                    if header.message_type == MessageType::LightField
                        && self.field_dimensions.is_some_and(|size| {
                            size.payload_len() != header.payload_length as usize
                        })
                    {
                        return Err(Error::InvalidLength);
                    }
                    self.sequence.accept(header.sequence)?;
                    Ok(header)
                });
                let header = header.inspect_err(|_| self.failed = true)?;
                self.body.reserve_exact(header.payload_length as usize);
                self.header = Some(header);
            }
            let header = self.header.expect("a complete header precedes its body");
            let remaining = header.payload_length as usize - self.body.len();
            let count = bytes.len().min(remaining);
            self.body.extend_from_slice(&bytes[..count]);
            bytes = &bytes[count..];
            if self.body.len() == header.payload_length as usize {
                self.header = None;
                self.header_len = 0;
                on_frame(header, &self.body);
                self.body.clear();
            }
        }
        Ok(())
    }

    /// Check that EOF falls between frames.
    pub fn finish(self) -> Result<(), Error> {
        if self.failed {
            return Err(Error::DecoderFailed);
        }
        if self.header_len != 0 {
            return Err(Error::TruncatedFrame);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_round_trips_across_registry_and_boundary_values() {
        for kind in 1..=10 {
            let message_type = MessageType::try_from(kind).unwrap();
            for sequence in [0, 1, 0x1234_5678, u32::MAX] {
                for payload_length in [0, 1, 255, 256, MAX_PAYLOAD_BYTES] {
                    let header = Header {
                        message_type,
                        sequence,
                        payload_length,
                    };
                    if payload_length != 0
                        && matches!(message_type, MessageType::Heartbeat | MessageType::Goodbye)
                    {
                        assert!(header.encode().is_err());
                    } else {
                        assert_eq!(Header::decode(&header.encode().unwrap()).unwrap(), header);
                    }
                }
            }
        }
    }
}
