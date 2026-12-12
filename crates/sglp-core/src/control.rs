use std::{collections::HashSet, fmt};

use serde::{
    de::{self, DeserializeOwned, MapAccess, SeqAccess, Visitor},
    Deserialize, Deserializer, Serialize,
};

use crate::{
    normalize, Dimensions, Direction, Error, FieldFormat, MessageType, RgbField,
    HEARTBEAT_INTERVAL_MS, IDLE_TIMEOUT_MS, MAX_PAYLOAD_BYTES, VERSION,
};

fn require(valid: bool, field: &'static str) -> Result<(), Error> {
    if valid {
        Ok(())
    } else {
        Err(Error::InvalidValue(field))
    }
}

fn printable_ascii(value: &str, max: usize) -> bool {
    (1..=max).contains(&value.len()) && value.bytes().all(|byte| (b' '..=b'~').contains(&byte))
}

fn lowercase_hex(value: &str, length: usize) -> bool {
    value.len() == length
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    deserializer: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(deserializer).map(Some)
}

/// Known capabilities or a forward-compatible request string.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum Capability {
    DirectionalLighting,
    Events,
    Unknown(String),
}

impl Capability {
    pub fn as_str(&self) -> &str {
        match self {
            Self::DirectionalLighting => "directional-lighting",
            Self::Events => "events",
            Self::Unknown(value) => value,
        }
    }
}

impl Serialize for Capability {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for Capability {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        Ok(match value.as_str() {
            "directional-lighting" => Self::DirectionalLighting,
            "events" => Self::Events,
            _ => Self::Unknown(value),
        })
    }
}

fn capabilities(values: &[Capability], allow_unknown: bool) -> Result<(), Error> {
    let unique: HashSet<_> = values.iter().map(Capability::as_str).collect();
    require(
        (1..=8).contains(&values.len())
            && values.len() == unique.len()
            && values.iter().all(|value| {
                let text = value.as_str();
                text.len() <= 64
                    && text.is_ascii()
                    && match value {
                        Capability::Unknown(_) => {
                            allow_unknown && !matches!(text, "directional-lighting" | "events")
                        }
                        _ => true,
                    }
            }),
        "capabilities",
    )
}

/// Bearer credential with redacted debug output.
#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Token(String);

impl Token {
    pub fn new(value: String) -> Result<Self, Error> {
        require(lowercase_hex(&value, 64), "token")?;
        Ok(Self(value))
    }

    pub fn expose_secret(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Token {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Token([redacted])")
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FieldRequest {
    pub width: u16,
    pub height: u16,
    pub format: FieldFormat,
    pub target_fps: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FieldGrant {
    pub width: u16,
    pub height: u16,
    pub format: FieldFormat,
    pub max_fps: u32,
    pub stale_after_ms: u32,
}

impl FieldGrant {
    pub fn dimensions(&self) -> Result<Dimensions, Error> {
        Dimensions::new(self.width, self.height)
    }

    pub fn decode_field<'a>(&self, bytes: &'a [u8]) -> Result<RgbField<'a>, Error> {
        RgbField::new(self.dimensions()?, bytes)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Hello {
    pub protocol_version: u8,
    pub application_id: String,
    pub application_name: String,
    pub token: Token,
    pub capabilities: Vec<Capability>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub field: Option<FieldRequest>,
}

impl Hello {
    pub fn validate(&self) -> Result<(), Error> {
        require(self.protocol_version == VERSION, "protocolVersion")?;
        require(printable_ascii(&self.application_id, 128), "applicationId")?;
        require(
            (1..=128).contains(&self.application_name.chars().count())
                && !self.application_name.chars().any(char::is_control),
            "applicationName",
        )?;
        require(lowercase_hex(self.token.expose_secret(), 64), "token")?;
        capabilities(&self.capabilities, true)?;
        require(
            self.field.is_some() == self.capabilities.contains(&Capability::DirectionalLighting),
            "field",
        )?;
        if let Some(field) = &self.field {
            Dimensions::new(field.width, field.height)?;
            require((1..=60).contains(&field.target_fps), "targetFps")?;
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EventLimits {
    pub max_duration_ms: u32,
    pub max_events_per_second: u32,
    pub max_active_events: u32,
    pub max_priority: u8,
}

impl Default for EventLimits {
    fn default() -> Self {
        Self {
            max_duration_ms: 10_000,
            max_events_per_second: 10,
            max_active_events: 32,
            max_priority: 2,
        }
    }
}

impl EventLimits {
    fn validate(&self) -> Result<(), Error> {
        let defaults = Self::default();
        require(
            (1..=defaults.max_duration_ms).contains(&self.max_duration_ms)
                && (1..=defaults.max_events_per_second).contains(&self.max_events_per_second)
                && (1..=defaults.max_active_events).contains(&self.max_active_events)
                && self.max_priority <= defaults.max_priority,
            "eventLimits",
        )
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Welcome {
    pub protocol_version: u8,
    pub session_id: String,
    pub capabilities: Vec<Capability>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub field: Option<FieldGrant>,
    pub heartbeat_interval_ms: u32,
    pub idle_timeout_ms: u32,
    pub max_payload_bytes: u32,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub event_limits: Option<EventLimits>,
}

impl Welcome {
    pub fn validate(&self) -> Result<(), Error> {
        require(self.protocol_version == VERSION, "protocolVersion")?;
        require(lowercase_hex(&self.session_id, 32), "sessionId")?;
        capabilities(&self.capabilities, false)?;
        require(
            self.field.is_some() == self.capabilities.contains(&Capability::DirectionalLighting),
            "field",
        )?;
        require(
            self.event_limits.is_some() == self.capabilities.contains(&Capability::Events),
            "eventLimits",
        )?;
        require(
            self.heartbeat_interval_ms == HEARTBEAT_INTERVAL_MS,
            "heartbeatIntervalMs",
        )?;
        require(self.idle_timeout_ms == IDLE_TIMEOUT_MS, "idleTimeoutMs")?;
        require(
            self.max_payload_bytes == MAX_PAYLOAD_BYTES,
            "maxPayloadBytes",
        )?;
        if let Some(field) = &self.field {
            field.dimensions()?;
            require((1..=60).contains(&field.max_fps), "maxFps")?;
            let minimum = 500_u32.max(3000_u32.div_ceil(field.max_fps));
            require(
                (minimum..=10_000).contains(&field.stale_after_ms),
                "staleAfterMs",
            )?;
        }
        if let Some(limits) = &self.event_limits {
            limits.validate()?;
        }
        Ok(())
    }

    pub fn validate_for(&self, hello: &Hello) -> Result<(), Error> {
        hello.validate()?;
        self.validate()?;
        require(
            self.capabilities
                .iter()
                .all(|value| hello.capabilities.contains(value)),
            "capabilities",
        )?;
        if let (Some(grant), Some(request)) = (&self.field, &hello.field) {
            require(grant.max_fps <= request.target_fps, "maxFps")?;
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EventTrigger {
    pub id: String,
    pub name: String,
    pub color: String,
    pub intensity: f64,
    pub duration_ms: u32,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub priority: Option<u8>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub direction: Option<Direction>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub spread_degrees: Option<f64>,
}

impl EventTrigger {
    pub fn effective_priority(&self) -> u8 {
        self.priority.unwrap_or(1)
    }

    pub fn validate(&self) -> Result<(), Error> {
        require(printable_ascii(&self.id, 64), "id")?;
        require(printable_ascii(&self.name, 96), "name")?;
        require(
            self.color.strip_prefix('#').is_some_and(|hex| {
                hex.len() == 6 && hex.bytes().all(|byte| byte.is_ascii_hexdigit())
            }),
            "color",
        )?;
        require((0.0..=1.0).contains(&self.intensity), "intensity")?;
        require((1..=10_000).contains(&self.duration_ms), "durationMs")?;
        require(self.effective_priority() <= 2, "priority")?;
        if let Some(direction) = self.direction {
            require(
                direction
                    .into_iter()
                    .all(|value| (-1.0..=1.0).contains(&value))
                    && direction.into_iter().any(|value| value != 0.0),
                "direction",
            )?;
        }
        if let Some(spread) = self.spread_degrees {
            require(
                self.direction.is_some() && spread > 0.0 && spread <= 360.0,
                "spreadDegrees",
            )?;
        }
        Ok(())
    }

    pub fn validate_for(&self, limits: &EventLimits) -> Result<(), Error> {
        self.validate()?;
        limits.validate()?;
        require(self.duration_ms <= limits.max_duration_ms, "durationMs")?;
        require(self.effective_priority() <= limits.max_priority, "priority")
    }

    /// Compute the reference angular weight. An absent direction represents the anchor.
    pub fn weight(&self, receiver: Option<Direction>) -> Result<f64, Error> {
        self.validate()?;
        let spread = self.spread_degrees.unwrap_or(90.0);
        let Some(target) = self.direction.filter(|_| spread != 360.0) else {
            return Ok(1.0);
        };
        let Some(receiver) = receiver else {
            return Ok(0.0);
        };
        let target = normalize(target)?;
        let receiver = normalize(receiver)?;
        let dot = target
            .into_iter()
            .zip(receiver)
            .map(|(a, b)| a * b)
            .sum::<f64>();
        let theta = dot.clamp(-1.0, 1.0).acos();
        let inner = (spread / 4.0).to_radians();
        // Tiny positive spreads may underflow in radians.
        if inner == 0.0 {
            return Ok(f64::from(theta == 0.0));
        }
        let t = ((theta - inner) / inner).clamp(0.0, 1.0);
        Ok(1.0 - t * t * (3.0 - 2.0 * t))
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EventCancel {
    pub id: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventOperation {
    Trigger,
    Cancel,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventStatus {
    Accepted,
    Suppressed,
    Rejected,
    Cancelled,
    NotFound,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EventResult {
    pub id: String,
    pub operation: EventOperation,
    pub status: EventStatus,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub reason: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ErrorMessage {
    pub code: String,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub message: Option<String>,
    pub fatal: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceState {
    Active,
    Standby,
    Stale,
    Disabled,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SourceStatus {
    pub state: SourceState,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ControlMessage {
    Hello(Hello),
    Welcome(Welcome),
    EventTrigger(EventTrigger),
    EventCancel(EventCancel),
    Heartbeat,
    Goodbye,
    Error(ErrorMessage),
    EventResult(EventResult),
    SourceStatus(SourceStatus),
}

impl ControlMessage {
    pub fn message_type(&self) -> MessageType {
        match self {
            Self::Hello(_) => MessageType::Hello,
            Self::Welcome(_) => MessageType::Welcome,
            Self::EventTrigger(_) => MessageType::EventTrigger,
            Self::EventCancel(_) => MessageType::EventCancel,
            Self::Heartbeat => MessageType::Heartbeat,
            Self::Goodbye => MessageType::Goodbye,
            Self::Error(_) => MessageType::Error,
            Self::EventResult(_) => MessageType::EventResult,
            Self::SourceStatus(_) => MessageType::SourceStatus,
        }
    }

    pub fn validate(&self) -> Result<(), Error> {
        match self {
            Self::Hello(value) => value.validate(),
            Self::Welcome(value) => value.validate(),
            Self::EventTrigger(value) => value.validate(),
            Self::EventCancel(value) => require(printable_ascii(&value.id, 64), "id"),
            Self::EventResult(value) => {
                require(printable_ascii(&value.id, 64), "id")?;
                require(
                    matches!(
                        (value.operation, value.status),
                        (_, EventStatus::Rejected)
                            | (
                                EventOperation::Trigger,
                                EventStatus::Accepted | EventStatus::Suppressed
                            )
                            | (
                                EventOperation::Cancel,
                                EventStatus::Cancelled | EventStatus::NotFound
                            )
                    ),
                    "status",
                )?;
                require(
                    value
                        .reason
                        .as_ref()
                        .is_none_or(|reason| !reason.is_empty()),
                    "reason",
                )
            }
            Self::Error(value) => {
                require(!value.code.is_empty(), "code")?;
                require(
                    value
                        .message
                        .as_ref()
                        .is_none_or(|message| message.chars().count() <= 256),
                    "message",
                )
            }
            Self::SourceStatus(value) => require(!value.reason.is_empty(), "reason"),
            Self::Heartbeat | Self::Goodbye => Ok(()),
        }
    }

    pub fn encode_payload(&self) -> Result<Vec<u8>, Error> {
        self.validate()?;
        let payload = match self {
            Self::Hello(value) => serde_json::to_vec(value),
            Self::Welcome(value) => serde_json::to_vec(value),
            Self::EventTrigger(value) => serde_json::to_vec(value),
            Self::EventCancel(value) => serde_json::to_vec(value),
            Self::Error(value) => serde_json::to_vec(value),
            Self::EventResult(value) => serde_json::to_vec(value),
            Self::SourceStatus(value) => serde_json::to_vec(value),
            Self::Heartbeat | Self::Goodbye => return Ok(Vec::new()),
        }
        .map_err(Error::InvalidJson)?;
        require(
            payload.len() <= MAX_PAYLOAD_BYTES as usize,
            "payload length",
        )?;
        Ok(payload)
    }

    pub fn decode(kind: MessageType, payload: &[u8]) -> Result<Self, Error> {
        require(
            payload.len() <= MAX_PAYLOAD_BYTES as usize,
            "payload length",
        )?;
        let value = match kind {
            MessageType::Hello => Self::Hello(parse_control_object(payload)?),
            MessageType::Welcome => Self::Welcome(parse_control_object(payload)?),
            MessageType::EventTrigger => Self::EventTrigger(parse_control_object(payload)?),
            MessageType::EventCancel => Self::EventCancel(parse_control_object(payload)?),
            MessageType::Error => Self::Error(parse_control_object(payload)?),
            MessageType::EventResult => Self::EventResult(parse_control_object(payload)?),
            MessageType::SourceStatus => Self::SourceStatus(parse_control_object(payload)?),
            MessageType::Heartbeat if payload.is_empty() => Self::Heartbeat,
            MessageType::Goodbye if payload.is_empty() => Self::Goodbye,
            MessageType::Heartbeat | MessageType::Goodbye => return Err(Error::InvalidLength),
            MessageType::LightField => return Err(Error::InvalidValue("control message type")),
        };
        value.validate()?;
        Ok(value)
    }
}

/// Parse an exact JSON object, rejecting duplicate keys even in ignored properties.
pub fn parse_control_object<T: DeserializeOwned>(payload: &[u8]) -> Result<T, Error> {
    require(
        payload.len() <= MAX_PAYLOAD_BYTES as usize,
        "payload length",
    )?;
    let mut decoder = serde_json::Deserializer::from_slice(payload);
    decoder
        .deserialize_map(UniqueKeys)
        .map_err(Error::InvalidJson)?;
    decoder.end().map_err(Error::InvalidJson)?;
    serde_json::from_slice(payload).map_err(Error::InvalidJson)
}

// Validate the complete JSON tree, including values the typed pass ignores.
struct UniqueKeys;

impl<'de> de::DeserializeSeed<'de> for UniqueKeys {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        deserializer.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for UniqueKeys {
    type Value = ();

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("JSON without duplicate keys")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        let mut keys = HashSet::new();
        while let Some(key) = map.next_key::<String>()? {
            if !keys.insert(key) {
                return Err(de::Error::custom("duplicate JSON key"));
            }
            map.next_value_seed(UniqueKeys)?;
        }
        Ok(())
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut sequence: A) -> Result<(), A::Error> {
        while sequence.next_element_seed(UniqueKeys)?.is_some() {}
        Ok(())
    }

    fn visit_bool<E: de::Error>(self, _: bool) -> Result<(), E> {
        Ok(())
    }
    fn visit_i64<E: de::Error>(self, _: i64) -> Result<(), E> {
        Ok(())
    }
    fn visit_u64<E: de::Error>(self, _: u64) -> Result<(), E> {
        Ok(())
    }
    fn visit_f64<E: de::Error>(self, value: f64) -> Result<(), E> {
        if value.is_finite() {
            Ok(())
        } else {
            Err(E::custom("non-finite JSON number"))
        }
    }
    fn visit_str<E: de::Error>(self, _: &str) -> Result<(), E> {
        Ok(())
    }
    fn visit_unit<E: de::Error>(self) -> Result<(), E> {
        Ok(())
    }
}

/// Recover an event ID for a syntactically valid request that failed typed validation.
pub fn event_request_id(payload: &[u8]) -> Result<String, Error> {
    #[derive(Deserialize)]
    struct RequestId {
        id: String,
    }
    let request: RequestId = parse_control_object(payload)?;
    require(printable_ascii(&request.id, 64), "id")?;
    Ok(request.id)
}
