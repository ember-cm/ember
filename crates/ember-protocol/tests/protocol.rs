#![cfg(test)]

use ember_protocol::{
    Data, Decoder, Frame, HEADER, Hello, Kind, MAX_BODY, MAX_DEPTH, PROTOCOL, Packed, Reply,
    Request, encode, from_body, to_body,
};

fn frame(kind: Kind, request: u32, body: &[u8]) -> Frame {
    Frame {
        kind,
        request,
        body: body.to_vec(),
    }
}

#[test]
fn frames_round_trip_even_when_split_into_single_bytes() {
    let frames = [
        frame(Kind::Hello, 0, b"hi"),
        frame(Kind::Request, 7, b""),
        frame(Kind::Data, 7, &[0u8; 1000]),
    ];
    let mut bytes = Vec::new();
    for item in &frames {
        bytes.extend(encode(item).unwrap());
    }
    let mut decoder = Decoder::new();
    let mut out = Vec::new();
    for byte in bytes {
        decoder.push(&[byte]);
        while let Some(item) = decoder.next_frame().unwrap() {
            out.push(item);
        }
    }
    assert_eq!(out, frames);
    assert_eq!(decoder.buffered(), 0);
}

#[test]
fn an_oversized_frame_is_rejected_from_its_header_alone() {
    let mut decoder = Decoder::new();
    let length = u32::try_from(MAX_BODY + HEADER - 4 + 1).unwrap();
    decoder.push(&length.to_be_bytes());
    let message = decoder.next_frame().unwrap_err().to_string();
    assert!(message.contains("over the limit"), "{message}");
    let body = vec![0u8; MAX_BODY + 1];
    assert!(encode(&frame(Kind::Data, 1, &body)).is_err());
    assert!(encode(&frame(Kind::Data, 1, &body[..MAX_BODY])).is_ok());
}

#[test]
fn short_frames_and_unknown_types_are_rejected() {
    let mut decoder = Decoder::new();
    decoder.push(&[0, 0, 0, 2, 1, 0]);
    assert!(
        decoder
            .next_frame()
            .unwrap_err()
            .to_string()
            .contains("too short")
    );
    let mut decoder = Decoder::new();
    decoder.push(&[0, 0, 0, 5, 99, 0, 0, 0, 1]);
    assert!(
        decoder
            .next_frame()
            .unwrap_err()
            .to_string()
            .contains("unknown frame type 99")
    );
}

#[test]
fn messages_round_trip() {
    let hello = Hello {
        protocol: PROTOCOL,
        version: "0.0.0".to_owned(),
        build: "abc".to_owned(),
    };
    assert_eq!(
        from_body::<Hello>(&to_body(&hello).unwrap()).unwrap(),
        hello
    );
    let request = Request::Module {
        name: "file".to_owned(),
        args: vec![1, 2, 3],
        check: true,
        timeout: Some(90),
    };
    assert_eq!(
        from_body::<Request>(&to_body(&request).unwrap()).unwrap(),
        request
    );
    let data = Data::Map(vec![
        ("rc".to_owned(), Data::Int(0)),
        ("stdout".to_owned(), Data::Str("ok".to_owned())),
        (
            "lines".to_owned(),
            Data::List(vec![Data::Null, Data::List(vec![]), Data::Map(vec![])]),
        ),
        ("raw".to_owned(), Data::Bytes(vec![0, 255])),
        ("ratio".to_owned(), Data::Float(0.5)),
        ("flag".to_owned(), Data::Bool(false)),
    ]);
    let reply = Reply {
        changed: true,
        failed: false,
        skipped: Some(ember_protocol::Skip::Unknown(
            ember_protocol::Text::new()
                .plain("commands do not run in ")
                .name("check"),
        )),
        changes: vec![ember_protocol::Change::add("create", "directory /srv")],
        data: Packed::from(data.clone()),
    };
    let back = from_body::<Reply>(&to_body(&reply).unwrap()).unwrap();
    assert!(back.changed);
    assert_eq!(back.data.unpack().unwrap(), data);
}

#[test]
fn trailing_bytes_are_rejected() {
    let mut body = to_body(&Hello {
        protocol: 1,
        version: String::new(),
        build: String::new(),
    })
    .unwrap();
    body.push(0);
    assert!(
        from_body::<Hello>(&body)
            .unwrap_err()
            .to_string()
            .contains("left over")
    );
}

fn nested(depth: usize) -> Data {
    let mut data = Data::Int(1);
    for _ in 0..depth {
        data = Data::List(vec![data]);
    }
    data
}

#[test]
fn nesting_is_limited() {
    let ok = to_body(&Reply {
        changed: false,
        failed: false,
        skipped: None,
        changes: Vec::new(),
        data: Packed::from(nested(MAX_DEPTH)),
    })
    .unwrap();
    let back = from_body::<Reply>(&ok).unwrap().data.unpack().unwrap();
    assert_eq!(back, nested(MAX_DEPTH));
    let deep = to_body(&Reply {
        changed: false,
        failed: false,
        skipped: None,
        changes: Vec::new(),
        data: Packed::from(nested(MAX_DEPTH + 1)),
    })
    .unwrap();
    let message = from_body::<Reply>(&deep)
        .unwrap()
        .data
        .unpack()
        .unwrap_err()
        .to_string();
    assert!(message.contains("nested deeper"), "{message}");
}

fn varint(mut value: u64, out: &mut Vec<u8>) {
    while value >= 0x80 {
        out.push(u8::try_from(value & 0x7f).unwrap() | 0x80);
        value >>= 7;
    }
    out.push(u8::try_from(value).unwrap());
}

#[test]
fn a_hostile_megabyte_of_nesting_does_not_overflow_the_stack() {
    let levels = 400_000u64;
    let mut body = vec![0u8, 0, 0, 0];
    varint(levels + 1, &mut body);
    for _ in 0..levels {
        body.extend([6, 1]);
    }
    body.extend([2, 2]);
    assert!(body.len() < MAX_BODY);
    let message = from_body::<Reply>(&body)
        .unwrap()
        .data
        .unpack()
        .unwrap_err()
        .to_string();
    assert!(message.contains("nested deeper"), "{message}");
    let mut shallow = vec![0u8, 0, 0, 0];
    varint(3, &mut shallow);
    shallow.extend([6, 1, 6, 1, 2, 2]);
    assert_eq!(
        from_body::<Reply>(&shallow).unwrap().data.unpack().unwrap(),
        Data::List(vec![Data::List(vec![Data::Int(1)])])
    );
}

#[test]
fn random_bytes_never_panic() {
    let mut state = 0x2545_f491_4f6c_dd1du64;
    for round in 0..20_000 {
        let length = round % 64;
        let bytes: Vec<u8> = (0..length)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                state.to_le_bytes()[0]
            })
            .collect();
        if let Ok(reply) = from_body::<Reply>(&bytes) {
            let _ = reply.data.unpack();
        }
        let _ = from_body::<Request>(&bytes);
        let mut decoder = Decoder::new();
        decoder.push(&bytes);
        while let Ok(Some(_)) = decoder.next_frame() {}
    }
}

#[test]
fn malformed_packed_data_is_rejected() {
    let mut map_value_without_key = vec![0u8, 0, 0, 0];
    varint(2, &mut map_value_without_key);
    map_value_without_key.extend([7, 1, 2, 2]);
    let message = from_body::<Reply>(&map_value_without_key)
        .unwrap()
        .data
        .unpack()
        .unwrap_err()
        .to_string();
    assert!(message.contains("without a key"), "{message}");
    let mut truncated = vec![0u8, 0, 0, 0];
    varint(1, &mut truncated);
    truncated.extend([6, 2]);
    let message = from_body::<Reply>(&truncated)
        .unwrap()
        .data
        .unpack()
        .unwrap_err()
        .to_string();
    assert!(message.contains("ends in the middle"), "{message}");
}
