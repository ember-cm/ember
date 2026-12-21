use crate::Error;

pub const HEADER: usize = 9;
pub const MAX_BODY: usize = 1 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Hello,
    Request,
    Data,
    DataEnd,
    Reply,
    Failure,
    Cancel,
}

impl Kind {
    fn byte(self) -> u8 {
        match self {
            Self::Hello => 1,
            Self::Request => 2,
            Self::Data => 3,
            Self::DataEnd => 4,
            Self::Reply => 5,
            Self::Failure => 6,
            Self::Cancel => 7,
        }
    }

    fn from_byte(byte: u8) -> Option<Self> {
        Some(match byte {
            1 => Self::Hello,
            2 => Self::Request,
            3 => Self::Data,
            4 => Self::DataEnd,
            5 => Self::Reply,
            6 => Self::Failure,
            7 => Self::Cancel,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    pub kind: Kind,
    pub request: u32,
    pub body: Vec<u8>,
}

pub fn encode(frame: &Frame) -> Result<Vec<u8>, Error> {
    if frame.body.len() > MAX_BODY {
        return Err(Error::new(format!(
            "frame body of {} bytes is over the limit of {MAX_BODY}",
            frame.body.len()
        )));
    }
    let length = u32::try_from(frame.body.len() + HEADER - 4)
        .map_err(|_| Error::new("frame body is too large"))?;
    let mut out = Vec::with_capacity(HEADER + frame.body.len());
    out.extend_from_slice(&length.to_be_bytes());
    out.push(frame.kind.byte());
    out.extend_from_slice(&frame.request.to_be_bytes());
    out.extend_from_slice(&frame.body);
    Ok(out)
}

#[derive(Debug, Default)]
pub struct Decoder {
    buffer: Vec<u8>,
}

impl Decoder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, bytes: &[u8]) {
        self.buffer.extend_from_slice(bytes);
    }

    pub fn next_frame(&mut self) -> Result<Option<Frame>, Error> {
        let Some(&[a, b, c, d]) = self.buffer.get(..4) else {
            return Ok(None);
        };
        let length = usize::try_from(u32::from_be_bytes([a, b, c, d]))
            .map_err(|_| Error::new("frame length does not fit"))?;
        let Some(body_length) = length.checked_sub(HEADER - 4) else {
            return Err(Error::new(format!("frame of {length} bytes is too short")));
        };
        if body_length > MAX_BODY {
            return Err(Error::new(format!(
                "frame body of {body_length} bytes is over the limit of {MAX_BODY}"
            )));
        }
        let Some(frame) = self.buffer.get(4..4 + length) else {
            return Ok(None);
        };
        let Some((&kind, rest)) = frame.split_first() else {
            return Err(Error::new("frame without a type"));
        };
        let kind = Kind::from_byte(kind)
            .ok_or_else(|| Error::new(format!("unknown frame type {kind}")))?;
        let Some((request, body)) = rest.split_first_chunk::<4>() else {
            return Err(Error::new("frame without a request id"));
        };
        let frame = Frame {
            kind,
            request: u32::from_be_bytes(*request),
            body: body.to_vec(),
        };
        self.buffer.drain(..4 + length);
        Ok(Some(frame))
    }

    pub fn buffered(&self) -> usize {
        self.buffer.len()
    }
}
