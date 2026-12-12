use serde_json::Value;
use sglp_core::*;

fn vectors() -> Value {
    serde_json::from_str(include_str!("../../../conformance/vectors/v1.json")).unwrap()
}

fn hex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
        .collect()
}

fn close<const N: usize>(actual: [f64; N], expected: [f64; N]) {
    for (actual, expected) in actual.into_iter().zip(expected) {
        assert!((actual - expected).abs() < 1e-10, "{actual} != {expected}");
    }
}

#[test]
fn headers_match_independent_bytes() {
    for vector in vectors()["headers"].as_array().unwrap() {
        let bytes = hex(vector["hex"].as_str().unwrap()).try_into().unwrap();
        let decoded = Header::decode(&bytes);
        if let Some(error) = vector["error"].as_str() {
            assert!(
                format!("{:?}", decoded.unwrap_err()).starts_with(error),
                "{vector}"
            );
        } else {
            let header = decoded.unwrap();
            assert_eq!(
                u64::from(header.message_type as u8),
                vector["type"].as_u64().unwrap()
            );
            assert_eq!(
                u64::from(header.payload_length),
                vector["length"].as_u64().unwrap()
            );
            assert_eq!(
                u64::from(header.sequence),
                vector["sequence"].as_u64().unwrap()
            );
            assert_eq!(header.encode().unwrap(), bytes);
        }
    }
}

#[test]
fn split_and_concatenated_streams() {
    let mut bytes = hex("53474c50010300008001000001000000");
    let payload = [255, 0, 0].repeat(128);
    bytes.extend_from_slice(&payload);
    bytes.extend(hex("53474c50010600000000000002000000"));
    assert_eq!(
        encode_frame(MessageType::LightField, 1, &payload).unwrap(),
        bytes[..400]
    );
    assert_eq!(decode_frame(&bytes[..400]).unwrap().1, payload);
    assert!(decode_frame(&bytes).is_err());
    for split in 0..=bytes.len() {
        let mut decoder = FrameDecoder::with_sequence(Sequence::expecting(1));
        let mut sequences = Vec::new();
        for part in [&bytes[..split], &bytes[split..]] {
            decoder
                .feed(part, |header, body| {
                    sequences.push(header.sequence);
                    assert_eq!(
                        body,
                        if header.sequence == 1 {
                            &payload[..]
                        } else {
                            &[]
                        }
                    );
                })
                .unwrap();
        }
        decoder.finish().unwrap();
        assert_eq!(sequences, [1, 2]);
    }
    let mut partial = FrameDecoder::with_sequence(Sequence::expecting(1));
    partial.feed(&bytes[..399], |_, _| unreachable!()).unwrap();
    assert!(matches!(partial.finish(), Err(Error::TruncatedFrame)));
}

#[test]
fn sequence_wraps_and_invalid_headers_do_not_grow_buffer() {
    let data = vectors();
    let headers = data["headers"].as_array().unwrap();
    let mut decoder = FrameDecoder::with_sequence(Sequence::expecting(u32::MAX));
    let bytes = [
        hex(headers[2]["hex"].as_str().unwrap()),
        hex(headers[3]["hex"].as_str().unwrap()),
    ]
    .concat();
    let mut seen = Vec::new();
    decoder
        .feed(&bytes, |header, _| seen.push(header.sequence))
        .unwrap();
    assert_eq!(seen, [u32::MAX, 0]);
    assert!(matches!(
        decoder.feed(&bytes, |_, _| unreachable!()),
        Err(Error::UnexpectedSequence { .. })
    ));
    assert!(matches!(
        decoder.feed(&[], |_, _| unreachable!()),
        Err(Error::DecoderFailed)
    ));

    let mut decoder = FrameDecoder::default();
    let oversized = hex(headers[9]["hex"].as_str().unwrap());
    assert!(matches!(
        decoder.feed(&oversized, |_, _| unreachable!()),
        Err(Error::OversizedPayload(_))
    ));
    assert_eq!(decoder.buffered_capacity(), HEADER_SIZE);

    let header = hex(headers[4]["hex"].as_str().unwrap());
    let mut decoder = FrameDecoder::default();
    decoder.feed(&header, |_, _| unreachable!()).unwrap();
    decoder
        .feed(&vec![0; MAX_PAYLOAD_BYTES as usize], |_, body| {
            assert_eq!(body.len(), MAX_PAYLOAD_BYTES as usize);
        })
        .unwrap();
    assert!(decoder.buffered_capacity() <= HEADER_SIZE + MAX_PAYLOAD_BYTES as usize);
}

#[test]
fn typed_control_payloads() {
    let mut valid = Vec::new();
    for vector in vectors()["control"].as_array().unwrap() {
        let kind = MessageType::try_from(vector["type"].as_u64().unwrap() as u8).unwrap();
        let bytes = vector["raw"].as_str().map_or_else(
            || serde_json::to_vec(&vector["json"]).unwrap(),
            |raw| raw.as_bytes().to_vec(),
        );
        let result = ControlMessage::decode(kind, &bytes);
        assert_eq!(
            result.is_ok(),
            vector["valid"].as_bool().unwrap(),
            "{vector}: {result:?}"
        );
        if let Ok(message) = result {
            assert_eq!(message.message_type(), kind);
            assert_eq!(
                ControlMessage::decode(kind, &message.encode_payload().unwrap()).unwrap(),
                message
            );
            valid.push(message);
        }
    }
    let ControlMessage::Hello(mut hello) = valid.remove(0) else {
        panic!("expected HELLO")
    };
    let ControlMessage::Welcome(mut welcome) = valid.remove(0) else {
        panic!("expected WELCOME")
    };
    assert!(welcome.validate_for(&hello).is_ok());
    assert!(!format!("{hello:?}").contains(hello.token.expose_secret()));
    hello.field.as_mut().unwrap().target_fps = 29;
    assert!(welcome.validate_for(&hello).is_err());
    welcome
        .capabilities
        .push(Capability::Unknown("future-extension".into()));
    assert!(welcome.validate().is_err());
    assert!(ControlMessage::decode(MessageType::EventCancel, b"{\"id\":\"\xff\"}").is_err());
}

#[test]
fn field_formats_and_coordinates() {
    let data = vectors();
    for vector in data["fields"].as_array().unwrap() {
        let size = Dimensions::new(
            vector["width"].as_u64().unwrap() as u16,
            vector["height"].as_u64().unwrap() as u16,
        )
        .unwrap();
        let color: Rgb8 = serde_json::from_value(vector["rgb"].clone()).unwrap();
        let bytes = RgbField::uniform(size, color);
        assert_eq!(bytes.len() as u64, vector["length"].as_u64().unwrap());
        assert_eq!(&bytes[..3], &color);
        assert!(RgbField::new(size, &bytes[..bytes.len() - 1]).is_err());
        assert!(RgbField::new(size, &[&bytes[..], &[0]].concat()).is_err());
        let field = RgbField::new(size, &bytes).unwrap();
        assert!(field.has_uniform_poles());
        close(
            field.sample(BEHIND).unwrap(),
            color.map(|value| f64::from(value) / 255.0),
        );
    }
    let size = Dimensions::SUPPORTED[0];
    for vector in data["coordinates16x8"].as_array().unwrap() {
        close(
            size.coordinates(serde_json::from_value(vector["direction"].clone()).unwrap())
                .unwrap(),
            serde_json::from_value(vector["uv"].clone()).unwrap(),
        );
    }
    for vector in data["cameraRotations"].as_array().unwrap() {
        let [x, y, z]: Direction = serde_json::from_value(vector["before"].clone()).unwrap();
        let yaw = vector["yawRightDegrees"].as_f64().unwrap().to_radians();
        let (sin, cos) = yaw.sin_cos();
        let after = [x * cos - y * sin, x * sin + y * cos, z];
        close(
            after,
            serde_json::from_value(vector["after"].clone()).unwrap(),
        );
        close(
            size.coordinates(after).unwrap(),
            serde_json::from_value(vector["uv16x8"].clone()).unwrap(),
        );
    }
}

#[test]
fn interpolation_wraps_and_uses_canonical_pole() {
    let size = Dimensions::SUPPORTED[0];
    let mut bytes = RgbField::uniform(size, [0, 0, 0]);
    bytes[0] = 255;
    bytes[4] = 255;
    for row in 1..size.height() - 1 {
        bytes[(row * size.width() + 15) * 3 + 2] = 255;
    }
    let field = RgbField::new(size, &bytes).unwrap();
    assert!(!field.has_uniform_poles());
    close(field.sample(UP).unwrap(), [1.0, 0.0, 0.0]);
    close(field.sample(DOWN).unwrap(), [0.0; 3]);
    let azimuth = std::f64::consts::PI * 15.0 / 16.0;
    close(
        field.sample([azimuth.sin(), azimuth.cos(), 0.0]).unwrap(),
        [0.0, 0.0, 0.5],
    );
    close(
        field.sample([1e-12, -1.0, 0.0]).unwrap(),
        field.sample([-1e-12, -1.0, 0.0]).unwrap(),
    );
}

#[test]
fn event_weight_and_negotiated_limits() {
    let vector = &vectors()["control"][2]["json"];
    let mut event: EventTrigger = serde_json::from_value(vector.clone()).unwrap();
    assert_eq!(event.weight(Some(RIGHT)).unwrap(), 1.0);
    assert_eq!(event.weight(Some(FORWARD)).unwrap(), 0.0);
    assert_eq!(event.weight(None).unwrap(), 0.0);
    let angle = 33.75_f64.to_radians();
    close(
        [event.weight(Some([angle.cos(), angle.sin(), 0.0])).unwrap()],
        [0.5],
    );
    event.spread_degrees = Some(360.0);
    assert_eq!(event.weight(None).unwrap(), 1.0);
    let limits = EventLimits {
        max_priority: 0,
        ..EventLimits::default()
    };
    event.priority = None;
    assert!(event.validate_for(&limits).is_err());
    event.priority = Some(0);
    assert!(event.validate_for(&limits).is_ok());
}

#[test]
fn negotiated_field_length_is_checked_before_allocation() {
    let mut decoder = FrameDecoder::with_sequence(Sequence::expecting(1));
    decoder
        .set_field_dimensions(Dimensions::SUPPORTED[1])
        .unwrap();
    let wrong_size = hex("53474c50010300008001000001000000");
    assert!(matches!(
        decoder.feed(&wrong_size, |_, _| unreachable!()),
        Err(Error::InvalidLength)
    ));
    assert_eq!(decoder.buffered_capacity(), HEADER_SIZE);
}
