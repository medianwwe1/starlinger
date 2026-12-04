//! Versioned, bounded host/guest contract for a future Java/ART mod runtime.
//!
//! The bridge owns validation and lifecycle state on the Rust side. It does not execute Java;
//! a VM adapter can exchange these messages without gaining direct access to engine memory.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

pub const PROTOCOL_VERSION: u32 = 1;
const MAX_COMMAND_BYTES: usize = 1 << 20;
const MAX_EVENT_BYTES: usize = 64 << 10;
const MAX_QUEUED_EVENTS: usize = 256;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum RegistryKind {
    Block, Item, Fluid, EntityType, BlockEntityType, StatusEffect, Particle,
    Sound, Biome, Dimension, Structure, WorldgenFeature, Recipe, Enchantment,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LogLevel { Trace, Debug, Info, Warn, Error }

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum GuestCommand {
    Register { kind: RegistryKind, id: String, definition: Value },
    Subscribe { event: String },
    EmitEvent { event: String, payload: Vec<u8> },
    Log { level: LogLevel, message: String },
    Ready,
    Fail { message: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lifecycle { Prepared, Started, Ready, Failed }

#[derive(Clone, Debug, PartialEq)]
pub struct Registration {
    pub kind: RegistryKind,
    pub id: String,
    pub definition: Value,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EventMessage {
    pub sequence: u64,
    pub name: String,
    pub payload: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BridgeError {
    InvalidModId,
    InvalidState { state: Lifecycle, operation: &'static str },
    CommandTooLarge,
    InvalidCommand(String),
    InvalidIdentifier(String),
    ForeignNamespace { expected: String, found: String },
    DuplicateRegistration { kind: RegistryKind, id: String },
    EventTooLarge,
    EventQueueFull,
    SequenceExhausted,
}

impl std::fmt::Display for BridgeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidModId => write!(f, "invalid Java mod id"),
            Self::InvalidState { state, operation } => write!(f, "cannot {operation} while Java mod is {state:?}"),
            Self::CommandTooLarge => write!(f, "Java bridge command exceeds the size limit"),
            Self::InvalidCommand(error) => write!(f, "invalid Java bridge command: {error}"),
            Self::InvalidIdentifier(id) => write!(f, "invalid Java bridge identifier: {id}"),
            Self::ForeignNamespace { expected, found } => write!(f, "Java mod namespace {found} does not match {expected}"),
            Self::DuplicateRegistration { kind, id } => write!(f, "duplicate Java registration {kind:?} {id}"),
            Self::EventTooLarge => write!(f, "Java bridge event exceeds the size limit"),
            Self::EventQueueFull => write!(f, "Java bridge event queue is full"),
            Self::SequenceExhausted => write!(f, "Java bridge event sequence exhausted"),
        }
    }
}
impl std::error::Error for BridgeError {}

/// A single Java mod's isolated registration and event boundary.
pub struct BridgeHost {
    mod_id: String,
    state: Lifecycle,
    registrations: BTreeMap<(RegistryKind, String), Value>,
    subscriptions: BTreeSet<String>,
    incoming: VecDeque<EventMessage>,
    outgoing: VecDeque<EventMessage>,
    next_sequence: u64,
}

impl BridgeHost {
    pub fn new(mod_id: impl Into<String>) -> Result<Self, BridgeError> {
        let mod_id = mod_id.into();
        if mod_id.is_empty() || mod_id.len() > 64
            || !mod_id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
            || !mod_id.as_bytes()[0].is_ascii_lowercase()
        {
            return Err(BridgeError::InvalidModId);
        }
        Ok(Self {
            mod_id, state: Lifecycle::Prepared, registrations: BTreeMap::new(),
            subscriptions: BTreeSet::new(), incoming: VecDeque::new(),
            outgoing: VecDeque::new(), next_sequence: 0,
        })
    }

    pub fn mod_id(&self) -> &str { &self.mod_id }
    pub fn state(&self) -> Lifecycle { self.state }
    pub fn registrations(&self) -> impl Iterator<Item = Registration> + '_ {
        self.registrations.iter().map(|((kind, id), definition)| Registration {
            kind: *kind, id: id.clone(), definition: definition.clone(),
        })
    }
    pub fn subscriptions(&self) -> impl Iterator<Item = &str> {
        self.subscriptions.iter().map(String::as_str)
    }

    pub fn start(&mut self) -> Result<(), BridgeError> {
        if self.state != Lifecycle::Prepared {
            return Err(BridgeError::InvalidState { state: self.state, operation: "start" });
        }
        self.state = Lifecycle::Started;
        Ok(())
    }

    /// Parse and apply one bounded command from the guest.
    pub fn process_json(&mut self, bytes: &[u8]) -> Result<(), BridgeError> {
        if bytes.len() > MAX_COMMAND_BYTES { return Err(BridgeError::CommandTooLarge); }
        let command: GuestCommand = serde_json::from_slice(bytes)
            .map_err(|error| BridgeError::InvalidCommand(error.to_string()))?;
        self.process(command)
    }

    pub fn process(&mut self, command: GuestCommand) -> Result<(), BridgeError> {
        if self.state != Lifecycle::Started {
            return Err(BridgeError::InvalidState { state: self.state, operation: "process guest command" });
        }
        match command {
            GuestCommand::Register { kind, id, definition } => {
                let namespace = validate_identifier(&id)?;
                if namespace != self.mod_id {
                    return Err(BridgeError::ForeignNamespace { expected: self.mod_id.clone(), found: namespace });
                }
                let key = (kind, id.clone());
                if self.registrations.contains_key(&key) {
                    return Err(BridgeError::DuplicateRegistration { kind, id });
                }
                self.registrations.insert(key, definition);
            }
            GuestCommand::Subscribe { event } => {
                validate_identifier(&event)?;
                self.subscriptions.insert(event);
            }
            GuestCommand::EmitEvent { event, payload } => {
                validate_identifier(&event)?;
                self.enqueue(false, event, payload)?;
            }
            GuestCommand::Log { level: _, message: _ } => {}
            GuestCommand::Ready => self.state = Lifecycle::Ready,
            GuestCommand::Fail { message: _ } => self.state = Lifecycle::Failed,
        }
        Ok(())
    }

    /// Deliver an engine event only when this mod subscribed to its exact identifier.
    pub fn dispatch(&mut self, event: &str, payload: &[u8]) -> Result<bool, BridgeError> {
        if self.state != Lifecycle::Ready { return Ok(false); }
        validate_identifier(event)?;
        if !self.subscriptions.contains(event) { return Ok(false); }
        self.enqueue(true, event.to_owned(), payload.to_vec())?;
        Ok(true)
    }

    /// Events waiting for the Java guest to consume.
    pub fn poll_guest_event(&mut self) -> Option<EventMessage> { self.incoming.pop_front() }
    /// Custom events emitted by the Java guest for the engine to consume.
    pub fn poll_engine_event(&mut self) -> Option<EventMessage> { self.outgoing.pop_front() }

    fn enqueue(&mut self, to_guest: bool, name: String, payload: Vec<u8>) -> Result<(), BridgeError> {
        if payload.len() > MAX_EVENT_BYTES { return Err(BridgeError::EventTooLarge); }
        let queue = if to_guest { &mut self.incoming } else { &mut self.outgoing };
        if queue.len() >= MAX_QUEUED_EVENTS { return Err(BridgeError::EventQueueFull); }
        let sequence = self.next_sequence;
        self.next_sequence = self.next_sequence.checked_add(1).ok_or(BridgeError::SequenceExhausted)?;
        queue.push_back(EventMessage { sequence, name, payload });
        Ok(())
    }
}

fn validate_identifier(value: &str) -> Result<String, BridgeError> {
    let identifier = sunrise_core::identifier::Identifier::parse_namespaced(value)
        .ok_or_else(|| BridgeError::InvalidIdentifier(value.to_owned()))?;
    Ok(identifier.namespace().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_mod_owned_registrations_and_freezes_after_ready() {
        let mut host = BridgeHost::new("example").unwrap();
        host.start().unwrap();
        host.process(GuestCommand::Register {
            kind: RegistryKind::Block, id: "example:machine".into(),
            definition: serde_json::json!({"hardness": 3.0}),
        }).unwrap();
        assert_eq!(host.registrations().count(), 1);
        assert!(matches!(host.process(GuestCommand::Register {
            kind: RegistryKind::Item, id: "minecraft:diamond".into(), definition: Value::Null,
        }), Err(BridgeError::ForeignNamespace { .. })));
        host.process(GuestCommand::Ready).unwrap();
        assert_eq!(host.state(), Lifecycle::Ready);
        assert!(matches!(host.process(GuestCommand::Register {
            kind: RegistryKind::Item, id: "example:tool".into(), definition: Value::Null,
        }), Err(BridgeError::InvalidState { .. })));
    }

    #[test]
    fn dispatches_only_subscribed_events_with_bounded_queues() {
        let mut host = BridgeHost::new("example").unwrap();
        host.start().unwrap();
        host.process(GuestCommand::Subscribe { event: "minecraft:tick".into() }).unwrap();
        host.process(GuestCommand::Ready).unwrap();
        assert!(!host.dispatch("minecraft:jump", b"ignored").unwrap());
        assert!(host.dispatch("minecraft:tick", b"tick").unwrap());
        let event = host.poll_guest_event().unwrap();
        assert_eq!(event.sequence, 0);
        assert_eq!(event.payload, b"tick");
    }

    #[test]
    fn accepts_json_commands_and_rejects_invalid_lifecycle() {
        let mut host = BridgeHost::new("example").unwrap();
        assert!(host.process_json(br#"{"type":"ready"}"#).is_err());
        host.start().unwrap();
        host.process_json(br#"{"type":"register","kind":"item","id":"example:wand","definition":{"max_stack":1}}"#).unwrap();
        assert_eq!(host.registrations().count(), 1);
    }
}
