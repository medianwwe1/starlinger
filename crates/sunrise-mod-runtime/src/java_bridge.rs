//! Versioned, bounded host/guest contract for a future Java/ART mod runtime.
//!
//! The bridge owns validation and lifecycle state on the Rust side. It does not execute Java;
//! a VM adapter can exchange these messages without gaining direct access to engine memory.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::{BTreeMap, BTreeSet, VecDeque}, sync::{LazyLock, Mutex}};

pub const PROTOCOL_VERSION: u32 = 1;
const MAX_COMMAND_BYTES: usize = 1 << 20;
const MAX_EVENT_BYTES: usize = 64 << 10;
const MAX_QUEUED_EVENTS: usize = 256;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum RegistryKind {
    Block, BlockState, Item, ItemGroup, Fluid, EntityType, EntityVisualProfile, EntityAttribute,
    BlockEntityType, StatusEffect, Particle, Sound, SoundEvent, Biome,
    Dimension, DimensionType, ChunkGenerator, Carver, Structure, StructurePiece,
    StructureSet, WorldgenFeature, PlacementModifier, WorldPreset, Recipe,
    RecipeSerializer, Enchantment, LootTable, LootCondition, LootFunction,
    Tag, DataComponent, KeyBinding, Screen, ConfigScreen, HudElement,
    RenderLayer, Model, Animation, Camera, NetworkChannel,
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

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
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
    AlreadyRunning(String),
    HostNotFound(String),
    RegistryPoisoned,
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
            Self::AlreadyRunning(id) => write!(f, "Java mod bridge already started: {id}"),
            Self::HostNotFound(id) => write!(f, "Java mod bridge not found: {id}"),
            Self::RegistryPoisoned => write!(f, "Java mod bridge registry is unavailable"),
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

    pub fn definition(&self, kind: RegistryKind, id: &str) -> Option<&Value> {
        self.registrations.get(&(kind, id.to_owned()))
    }

    /// Reject a mod that becomes ready with world-generation references the game cannot resolve.
    /// Registrations may arrive in any order, so this is checked at the readiness boundary.
    fn validate_worldgen_dependencies(&self) -> Result<(), BridgeError> {
        let require = |source: &str, kind: RegistryKind, target: &str| {
            // Vanilla and dependency-mod namespaces are resolved by the combined game registry;
            // only this host's own namespace can be checked against its private registration map.
            if target.split_once(':').is_some_and(|(namespace, _)| namespace != self.mod_id) {
                return Ok(());
            }
            if self.registrations.contains_key(&(kind, target.to_owned())) {
                Ok(())
            } else {
                Err(BridgeError::InvalidCommand(format!(
                    "Java worldgen registration {source} references missing {kind:?} {target}"
                )))
            }
        };

        for ((kind, id), definition) in &self.registrations {
            match kind {
                RegistryKind::Dimension | RegistryKind::DimensionType => {
                    let dimension: crate::worldgen_runtime::JavaDimensionDefinition =
                        serde_json::from_value(definition.clone())
                            .map_err(|error| BridgeError::InvalidCommand(error.to_string()))?;
                    require(id, RegistryKind::ChunkGenerator, &dimension.generator)?;
                    match &dimension.biome_source {
                        crate::worldgen_runtime::BiomeSourceDefinition::Fixed { biome } => {
                            require(id, RegistryKind::Biome, biome)?;
                        }
                        crate::worldgen_runtime::BiomeSourceDefinition::Checkerboard { biomes, .. }
                        | crate::worldgen_runtime::BiomeSourceDefinition::MultiNoise { biomes } => {
                            for biome in biomes {
                                require(id, RegistryKind::Biome, biome)?;
                            }
                        }
                    }
                }
                RegistryKind::ChunkGenerator => {
                    let generator: crate::worldgen_runtime::JavaChunkGeneratorDefinition =
                        serde_json::from_value(definition.clone())
                            .map_err(|error| BridgeError::InvalidCommand(error.to_string()))?;
                    require(id, RegistryKind::Block, &generator.surface_block)?;
                    require(id, RegistryKind::Block, &generator.subsurface_block)?;
                }
                RegistryKind::WorldgenFeature => {
                    let ore: crate::worldgen_runtime::JavaOreDefinition =
                        serde_json::from_value(definition.clone())
                            .map_err(|error| BridgeError::InvalidCommand(error.to_string()))?;
                    require(id, RegistryKind::Block, &ore.block)?;
                    require(id, RegistryKind::Block, &ore.replaces)?;
                }
                _ => {}
            }
        }
        Ok(())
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
        match command {
            GuestCommand::Register { kind, id, definition } => {
                if self.state != Lifecycle::Started {
                    return Err(BridgeError::InvalidState { state: self.state, operation: "register content" });
                }
                let namespace = validate_identifier(&id)?;
                if namespace != self.mod_id {
                    return Err(BridgeError::ForeignNamespace { expected: self.mod_id.clone(), found: namespace });
                }
                let definition_id = match kind {
                    RegistryKind::Model => {
                        let value: crate::entity_visual_runtime::CustomEntityModel = serde_json::from_value(definition.clone())
                            .map_err(|error| BridgeError::InvalidCommand(format!("invalid Java entity model: {error}")))?;
                        value.validate(&self.mod_id).map_err(BridgeError::InvalidCommand)?;
                        value.id
                    }
                    RegistryKind::Animation => {
                        let value: crate::entity_visual_runtime::CustomEntityAnimation = serde_json::from_value(definition.clone())
                            .map_err(|error| BridgeError::InvalidCommand(format!("invalid Java entity animation: {error}")))?;
                        let model_value = self.registrations.get(&(RegistryKind::Model, value.model.clone()))
                            .ok_or_else(|| BridgeError::InvalidCommand(format!("animation references unregistered model {}", value.model)))?;
                        let model: crate::entity_visual_runtime::CustomEntityModel = serde_json::from_value(model_value.clone())
                            .map_err(|error| BridgeError::InvalidCommand(error.to_string()))?;
                        value.validate(&self.mod_id, &model).map_err(BridgeError::InvalidCommand)?;
                        value.id
                    }
                    RegistryKind::Particle => {
                        let value: crate::entity_visual_runtime::CustomParticleDefinition = serde_json::from_value(definition.clone())
                            .map_err(|error| BridgeError::InvalidCommand(format!("invalid Java particle: {error}")))?;
                        value.validate(&self.mod_id).map_err(BridgeError::InvalidCommand)?;
                        value.id
                    }
                    RegistryKind::Sound | RegistryKind::SoundEvent => {
                        let value: crate::entity_visual_runtime::CustomSoundDefinition = serde_json::from_value(definition.clone())
                            .map_err(|error| BridgeError::InvalidCommand(format!("invalid Java sound event: {error}")))?;
                        value.validate(&self.mod_id).map_err(BridgeError::InvalidCommand)?;
                        value.id
                    }
                    RegistryKind::EntityVisualProfile => {
                        let value: crate::entity_visual_runtime::EntityVisualProfile = serde_json::from_value(definition.clone())
                            .map_err(|error| BridgeError::InvalidCommand(format!("invalid Java entity visual profile: {error}")))?;
                        if !self.registrations.contains_key(&(RegistryKind::EntityType, value.entity.clone())) {
                            return Err(BridgeError::InvalidCommand(format!("visual profile references unregistered entity {}", value.entity)));
                        }
                        let model_value = self.registrations.get(&(RegistryKind::Model, value.model.clone()))
                            .ok_or_else(|| BridgeError::InvalidCommand(format!("visual profile references unregistered model {}", value.model)))?;
                        let model: crate::entity_visual_runtime::CustomEntityModel = serde_json::from_value(model_value.clone())
                            .map_err(|error| BridgeError::InvalidCommand(error.to_string()))?;
                        let animations = self.registrations.iter().filter_map(|((kind, id), value)| {
                            if *kind != RegistryKind::Animation { return None; }
                            serde_json::from_value::<crate::entity_visual_runtime::CustomEntityAnimation>(value.clone())
                                .ok().map(|animation| (id.clone(), animation.model))
                        }).collect::<BTreeMap<_, _>>();
                        let particles = self.registrations.keys().filter(|(kind, _)| *kind == RegistryKind::Particle).map(|(_, id)| id.clone()).collect::<BTreeSet<_>>();
                        let sounds = self.registrations.keys().filter(|(kind, _)| matches!(*kind, RegistryKind::Sound | RegistryKind::SoundEvent)).map(|(_, id)| id.clone()).collect::<BTreeSet<_>>();
                        value.validate(&self.mod_id, &model, &animations, &particles, &sounds).map_err(BridgeError::InvalidCommand)?;
                        value.id
                    }
                    RegistryKind::EntityType => {
                        let value: crate::entity_ai::CustomEntityDefinition = serde_json::from_value(definition.clone())
                            .map_err(|error| BridgeError::InvalidCommand(format!("invalid custom entity definition: {error}")))?;
                        value.validate(&self.mod_id).map_err(BridgeError::InvalidCommand)?;
                        value.id
                    }
                    RegistryKind::Block => {
                        let value: crate::content_runtime::JavaBlockDefinition = serde_json::from_value(definition.clone())
                            .map_err(|error| BridgeError::InvalidCommand(format!("invalid Java block definition: {error}")))?;
                        value.validate(&self.mod_id).map_err(BridgeError::InvalidCommand)?;
                        value.id
                    }
                    RegistryKind::Item => {
                        let value: crate::content_runtime::JavaItemDefinition = serde_json::from_value(definition.clone())
                            .map_err(|error| BridgeError::InvalidCommand(format!("invalid Java item definition: {error}")))?;
                        value.validate(&self.mod_id).map_err(BridgeError::InvalidCommand)?;
                        value.id
                    }
                    RegistryKind::Recipe => {
                        let value: crate::content_runtime::JavaRecipeDefinition = serde_json::from_value(definition.clone())
                            .map_err(|error| BridgeError::InvalidCommand(format!("invalid Java recipe definition: {error}")))?;
                        value.validate(&self.mod_id).map_err(BridgeError::InvalidCommand)?;
                        value.id
                    }
                    RegistryKind::LootTable => {
                        let value: crate::content_runtime::JavaLootTableDefinition = serde_json::from_value(definition.clone())
                            .map_err(|error| BridgeError::InvalidCommand(format!("invalid Java loot table definition: {error}")))?;
                        value.validate(&self.mod_id).map_err(BridgeError::InvalidCommand)?;
                        value.id
                    }
                    RegistryKind::Biome => {
                        let value: crate::worldgen_runtime::JavaBiomeDefinition = serde_json::from_value(definition.clone())
                            .map_err(|error| BridgeError::InvalidCommand(format!("invalid Java biome definition: {error}")))?;
                        value.validate(&self.mod_id).map_err(BridgeError::InvalidCommand)?;
                        value.id
                    }
                    RegistryKind::Dimension | RegistryKind::DimensionType => {
                        let value: crate::worldgen_runtime::JavaDimensionDefinition = serde_json::from_value(definition.clone())
                            .map_err(|error| BridgeError::InvalidCommand(format!("invalid Java dimension definition: {error}")))?;
                        value.validate(&self.mod_id).map_err(BridgeError::InvalidCommand)?;
                        value.id
                    }
                    RegistryKind::ChunkGenerator => {
                        let value: crate::worldgen_runtime::JavaChunkGeneratorDefinition = serde_json::from_value(definition.clone())
                            .map_err(|error| BridgeError::InvalidCommand(format!("invalid Java chunk generator definition: {error}")))?;
                        value.validate(&self.mod_id).map_err(BridgeError::InvalidCommand)?;
                        value.id
                    }
                    RegistryKind::Structure | RegistryKind::StructureSet => {
                        let value: crate::worldgen_runtime::JavaStructureDefinition = serde_json::from_value(definition.clone())
                            .map_err(|error| BridgeError::InvalidCommand(format!("invalid Java structure definition: {error}")))?;
                        value.validate(&self.mod_id).map_err(BridgeError::InvalidCommand)?;
                        value.id
                    }
                    RegistryKind::WorldgenFeature => {
                        let value: crate::worldgen_runtime::JavaOreDefinition = serde_json::from_value(definition.clone())
                            .map_err(|error| BridgeError::InvalidCommand(format!("invalid Java ore feature definition: {error}")))?;
                        value.validate(&self.mod_id).map_err(BridgeError::InvalidCommand)?;
                        value.id
                    }
                    _ => id.clone(),
                };
                if definition_id != id {
                    return Err(BridgeError::InvalidCommand(
                        "content definition id does not match its registry id".to_owned(),
                    ));
                }
                let key = (kind, id.clone());
                if self.registrations.contains_key(&key) {
                    return Err(BridgeError::DuplicateRegistration { kind, id });
                }
                self.registrations.insert(key, definition);
            }
            GuestCommand::Subscribe { event } => {
                if self.state != Lifecycle::Started {
                    return Err(BridgeError::InvalidState { state: self.state, operation: "subscribe to events" });
                }
                validate_identifier(&event)?;
                self.subscriptions.insert(event);
            }
            GuestCommand::EmitEvent { event, payload } => {
                if !matches!(self.state, Lifecycle::Started | Lifecycle::Ready) {
                    return Err(BridgeError::InvalidState { state: self.state, operation: "emit an event" });
                }
                validate_identifier(&event)?;
                self.enqueue(false, event, payload)?;
            }
            GuestCommand::Log { level: _, message: _ } => {
                if !matches!(self.state, Lifecycle::Started | Lifecycle::Ready) {
                    return Err(BridgeError::InvalidState { state: self.state, operation: "write a log message" });
                }
            }
            GuestCommand::Ready => {
                if self.state != Lifecycle::Started {
                    return Err(BridgeError::InvalidState { state: self.state, operation: "mark ready" });
                }
                self.validate_worldgen_dependencies()?;
                self.state = Lifecycle::Ready;
            }
            GuestCommand::Fail { message: _ } => {
                if !matches!(self.state, Lifecycle::Started | Lifecycle::Ready) {
                    return Err(BridgeError::InvalidState { state: self.state, operation: "fail" });
                }
                self.state = Lifecycle::Failed;
            }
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
    fn serializes_extended_fabric_registry_categories() {
        let kinds = [
            RegistryKind::BlockState, RegistryKind::ItemGroup, RegistryKind::EntityAttribute,
            RegistryKind::SoundEvent, RegistryKind::DimensionType, RegistryKind::ChunkGenerator,
            RegistryKind::Carver, RegistryKind::StructurePiece, RegistryKind::StructureSet,
            RegistryKind::PlacementModifier, RegistryKind::WorldPreset, RegistryKind::RecipeSerializer,
            RegistryKind::LootTable, RegistryKind::LootCondition, RegistryKind::LootFunction,
            RegistryKind::Tag, RegistryKind::DataComponent, RegistryKind::KeyBinding,
            RegistryKind::Screen, RegistryKind::ConfigScreen, RegistryKind::HudElement,
            RegistryKind::RenderLayer, RegistryKind::Model, RegistryKind::Animation,
            RegistryKind::Camera, RegistryKind::NetworkChannel,
        ];
        for kind in kinds {
            let encoded = serde_json::to_string(&kind).unwrap();
            let decoded: RegistryKind = serde_json::from_str(&encoded).unwrap();
            assert_eq!(decoded, kind);
        }
    }

    #[test]
    fn validates_mod_owned_registrations_and_freezes_after_ready() {
        let mut host = BridgeHost::new("example").unwrap();
        host.start().unwrap();
        host.process(GuestCommand::Register {
            kind: RegistryKind::Block, id: "example:machine".into(),
            definition: serde_json::json!({"id":"example:machine","hardness":3.0,"blast_resistance":6.0,"luminance":0,"solid":true,"replaceable":false}),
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
    fn validates_java_custom_entity_definitions_and_ai_goals() {
        let mut host = BridgeHost::new("example").unwrap();
        host.start().unwrap();
        let definition = serde_json::json!({
            "id": "example:brute",
            "width": 0.9,
            "height": 2.2,
            "max_health": 40.0,
            "movement_speed": 0.25,
            "attack_damage": 6.0,
            "goals": [
                {"priority": 0, "kind": "melee_attack", "range": 16.0, "speed_multiplier": 1.2},
                {"priority": 1, "kind": "wander", "range": 16.0, "speed_multiplier": 0.8}
            ]
        });
        host.process(GuestCommand::Register {
            kind: RegistryKind::EntityType,
            id: "example:brute".into(),
            definition: definition.clone(),
        }).unwrap();
        let mut invalid = definition;
        invalid["width"] = serde_json::json!(-4.0);
        assert!(matches!(host.process(GuestCommand::Register {
            kind: RegistryKind::EntityType,
            id: "example:broken".into(),
            definition: invalid,
        }), Err(BridgeError::InvalidCommand(_))));
    }

    #[test]
    fn validates_blocks_items_recipes_and_loot_before_registration() {
        let mut host = BridgeHost::new("example").unwrap();
        host.start().unwrap();
        let cases = [
            (RegistryKind::Block, "example:lamp", serde_json::json!({
                "id":"example:lamp","hardness":1.0,"blast_resistance":2.0,"luminance":10,
                "solid":true,"replaceable":false,
                "behaviors":[{"event":"use","actions":[{"action":"set_state","property":"lit","value":"true"}]}]
            })),
            (RegistryKind::Item, "example:blade", serde_json::json!({
                "id":"example:blade","max_stack":1,"durability":500,
                "attack_damage":8.0,"attack_speed":1.6,"use_behavior":{"kind":"none"}
            })),
            (RegistryKind::Recipe, "example:alloy", serde_json::json!({
                "id":"example:alloy","shapeless":true,
                "ingredients":[{"item":"example:ore","count":2}],
                "output":{"item":"example:ingot","count":1}
            })),
            (RegistryKind::LootTable, "example:ore_drops", serde_json::json!({
                "id":"example:ore_drops","pools":[{"rolls":1,"entries":[
                    {"item":"example:nugget","weight":1,"min_count":1,"max_count":2}
                ]}]
            })),
        ];
        for (kind, id, definition) in cases {
            host.process(GuestCommand::Register { kind, id: id.into(), definition }).unwrap();
        }
        assert_eq!(host.registrations().count(), 4);
        let invalid_block = serde_json::json!({
            "id":"example:bad_block","hardness":-1.0,"blast_resistance":1.0,
            "luminance":0,"solid":true,"replaceable":false
        });
        assert!(matches!(host.process(GuestCommand::Register {
            kind: RegistryKind::Block, id:"example:bad_block".into(), definition:invalid_block
        }), Err(BridgeError::InvalidCommand(_))));
        let invalid_item = serde_json::json!({
            "id":"example:bad_item","max_stack":0,"attack_damage":1.0,
            "attack_speed":1.0,"use_behavior":{"kind":"none"}
        });
        assert!(matches!(host.process(GuestCommand::Register {
            kind: RegistryKind::Item, id:"example:bad_item".into(), definition:invalid_item
        }), Err(BridgeError::InvalidCommand(_))));
    }

    #[test]
    fn validates_entity_model_animation_particle_sound_and_visual_profile() {
        let mut host = BridgeHost::new("example").unwrap();
        host.start().unwrap();
        let entity = serde_json::json!({
            "id":"example:brute","width":0.9,"height":2.2,"max_health":40.0,
            "movement_speed":0.25,"attack_damage":6.0,"goals":[]
        });
        host.process(GuestCommand::Register { kind: RegistryKind::EntityType, id:"example:brute".into(), definition:entity }).unwrap();
        let model = serde_json::json!({
            "id":"example:brute_model","texture":"example:textures/entity/brute",
            "texture_width":64,"texture_height":64,
            "bones":[
                {"name":"root","pivot":[0.0,0.0,0.0],"cuboids":[{"origin":[-4.0,0.0,-2.0],"size":[8.0,12.0,4.0],"uv":[0,0]}]},
                {"name":"head","parent":"root","pivot":[0.0,12.0,0.0],"cuboids":[{"origin":[-4.0,0.0,-4.0],"size":[8.0,8.0,8.0],"uv":[0,16]}]}
            ]
        });
        host.process(GuestCommand::Register { kind: RegistryKind::Model, id:"example:brute_model".into(), definition:model }).unwrap();
        let animation = serde_json::json!({
            "id":"example:walk","model":"example:brute_model","duration_ticks":10.0,"looping":true,
            "tracks":[{"bone":"head","keyframes":[{"time":0.0},{"time":10.0,"rotation":[0.0,30.0,0.0]}]}]
        });
        host.process(GuestCommand::Register { kind: RegistryKind::Animation, id:"example:walk".into(), definition:animation }).unwrap();
        let particle = serde_json::json!({"id":"example:spark","lifetime_ticks":24,"gravity":0.1,"max_speed":2.0,"color":16755251});
        host.process(GuestCommand::Register { kind: RegistryKind::Particle, id:"example:spark".into(), definition:particle }).unwrap();
        let sound = serde_json::json!({"id":"example:roar","asset":"example:entity/roar","category":"hostile","volume":1.0,"pitch":0.9,"distance":32.0});
        host.process(GuestCommand::Register { kind: RegistryKind::Sound, id:"example:roar".into(), definition:sound }).unwrap();
        let profile = serde_json::json!({
            "id":"example:brute_visual","entity":"example:brute","model":"example:brute_model",
            "animations":{"walk":"example:walk"},
            "bindings":[{"event":"hurt","effects":[{"kind":"particle","id":"example:spark","count":4},{"kind":"sound","id":"example:roar"}]}]
        });
        host.process(GuestCommand::Register { kind: RegistryKind::EntityVisualProfile, id:"example:brute_visual".into(), definition:profile }).unwrap();
        assert_eq!(host.registrations().count(), 6);
        let bad_profile = serde_json::json!({
            "id":"example:bad_visual","entity":"example:brute","model":"example:brute_model",
            "animations":{},"bindings":[{"event":"death","effects":[{"kind":"particle","id":"example:missing","count":1}]}]
        });
        assert!(matches!(host.process(GuestCommand::Register { kind: RegistryKind::EntityVisualProfile, id:"example:bad_visual".into(), definition:bad_profile }), Err(BridgeError::InvalidCommand(_))));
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
        host.process_json(br#"{"type":"register","kind":"item","id":"example:wand","definition":{"id":"example:wand","max_stack":1,"attack_damage":0.0,"attack_speed":0.0,"use_behavior":{"kind":"none"}}}"#).unwrap();
        assert_eq!(host.registrations().count(), 1);
    }
}

static HOSTS: LazyLock<Mutex<BTreeMap<String, BridgeHost>>> =
    LazyLock::new(|| Mutex::new(BTreeMap::new()));

/// Start one isolated bridge session for a Java mod.
pub fn start_mod(mod_id: &str) -> Result<(), BridgeError> {
    let mut hosts = HOSTS.lock().map_err(|_| BridgeError::RegistryPoisoned)?;
    if hosts.contains_key(mod_id) { return Err(BridgeError::AlreadyRunning(mod_id.to_owned())); }
    let mut host = BridgeHost::new(mod_id)?;
    host.start()?;
    hosts.insert(mod_id.to_owned(), host);
    Ok(())
}

/// Apply one JSON command from a Java guest to its isolated bridge session.
pub fn command_mod(mod_id: &str, command: &[u8]) -> Result<(), BridgeError> {
    let mut hosts = HOSTS.lock().map_err(|_| BridgeError::RegistryPoisoned)?;
    hosts.get_mut(mod_id).ok_or_else(|| BridgeError::HostNotFound(mod_id.to_owned()))?.process_json(command)
}

/// Dispatch an engine event to one Java mod, respecting its subscription list.
pub fn dispatch_mod_event(mod_id: &str, event: &str, payload: &[u8]) -> Result<bool, BridgeError> {
    let mut hosts = HOSTS.lock().map_err(|_| BridgeError::RegistryPoisoned)?;
    hosts.get_mut(mod_id).ok_or_else(|| BridgeError::HostNotFound(mod_id.to_owned()))?.dispatch(event, payload)
}

/// Take the next event delivered by the engine for the Java guest.
pub fn poll_guest_event(mod_id: &str) -> Result<Option<EventMessage>, BridgeError> {
    let mut hosts = HOSTS.lock().map_err(|_| BridgeError::RegistryPoisoned)?;
    Ok(hosts.get_mut(mod_id).ok_or_else(|| BridgeError::HostNotFound(mod_id.to_owned()))?.poll_guest_event())
}

/// Take the next custom event emitted by the Java guest for the engine.
pub fn poll_engine_event(mod_id: &str) -> Result<Option<EventMessage>, BridgeError> {
    let mut hosts = HOSTS.lock().map_err(|_| BridgeError::RegistryPoisoned)?;
    Ok(hosts.get_mut(mod_id).ok_or_else(|| BridgeError::HostNotFound(mod_id.to_owned()))?.poll_engine_event())
}

/// Evaluate a registered block's behavior list for a real engine block event.
pub fn evaluate_block_event(
    mod_id: &str, block_id: &str, event: crate::content_runtime::BlockEvent,
) -> Result<Option<Vec<crate::content_runtime::BlockAction>>, BridgeError> {
    let hosts = HOSTS.lock().map_err(|_| BridgeError::RegistryPoisoned)?;
    let host = hosts.get(mod_id).ok_or_else(|| BridgeError::HostNotFound(mod_id.to_owned()))?;
    let Some(value) = host.definition(RegistryKind::Block, block_id) else { return Ok(None); };
    let block: crate::content_runtime::JavaBlockDefinition = serde_json::from_value(value.clone())
        .map_err(|error| BridgeError::InvalidCommand(error.to_string()))?;
    Ok(Some(block.actions_for(crate::content_runtime::BlockActionContext { event })))
}

/// Match a registered shapeless recipe against the exact crafting inventory.
pub fn match_shapeless_recipe(
    mod_id: &str, recipe_id: &str, inventory: &BTreeMap<String, u16>,
) -> Result<Option<crate::content_runtime::Ingredient>, BridgeError> {
    let hosts = HOSTS.lock().map_err(|_| BridgeError::RegistryPoisoned)?;
    let host = hosts.get(mod_id).ok_or_else(|| BridgeError::HostNotFound(mod_id.to_owned()))?;
    let Some(value) = host.definition(RegistryKind::Recipe, recipe_id) else { return Ok(None); };
    let recipe: crate::content_runtime::JavaRecipeDefinition = serde_json::from_value(value.clone())
        .map_err(|error| BridgeError::InvalidCommand(error.to_string()))?;
    Ok(recipe.matches_shapeless(inventory).then_some(recipe.output))
}

/// Roll a registered loot table deterministically using the world's supplied seed.
pub fn roll_loot_table(
    mod_id: &str, loot_id: &str, seed: u64,
) -> Result<Option<BTreeMap<String, u32>>, BridgeError> {
    let hosts = HOSTS.lock().map_err(|_| BridgeError::RegistryPoisoned)?;
    let host = hosts.get(mod_id).ok_or_else(|| BridgeError::HostNotFound(mod_id.to_owned()))?;
    let Some(value) = host.definition(RegistryKind::LootTable, loot_id) else { return Ok(None); };
    let table: crate::content_runtime::JavaLootTableDefinition = serde_json::from_value(value.clone())
        .map_err(|error| BridgeError::InvalidCommand(error.to_string()))?;
    Ok(Some(table.roll(seed)))
}

/// Retrieve a validated Java item definition for inventory/combat adapters.
pub fn item_definition(
    mod_id: &str, item_id: &str,
) -> Result<Option<crate::content_runtime::JavaItemDefinition>, BridgeError> {
    let hosts = HOSTS.lock().map_err(|_| BridgeError::RegistryPoisoned)?;
    let host = hosts.get(mod_id).ok_or_else(|| BridgeError::HostNotFound(mod_id.to_owned()))?;
    host.definition(RegistryKind::Item, item_id).map(|value| {
        serde_json::from_value(value.clone()).map_err(|error| BridgeError::InvalidCommand(error.to_string()))
    }).transpose()
}

/// Retrieve a validated custom entity model for the client model-baking adapter.
pub fn entity_model_definition(mod_id: &str, model_id: &str) -> Result<Option<crate::entity_visual_runtime::CustomEntityModel>, BridgeError> {
    let hosts = HOSTS.lock().map_err(|_| BridgeError::RegistryPoisoned)?;
    let host = hosts.get(mod_id).ok_or_else(|| BridgeError::HostNotFound(mod_id.to_owned()))?;
    host.definition(RegistryKind::Model, model_id).map(|value| serde_json::from_value(value.clone())
        .map_err(|error| BridgeError::InvalidCommand(error.to_string()))).transpose()
}

/// Retrieve a validated animation track set for a registered entity model.
pub fn entity_animation_definition(mod_id: &str, animation_id: &str) -> Result<Option<crate::entity_visual_runtime::CustomEntityAnimation>, BridgeError> {
    let hosts = HOSTS.lock().map_err(|_| BridgeError::RegistryPoisoned)?;
    let host = hosts.get(mod_id).ok_or_else(|| BridgeError::HostNotFound(mod_id.to_owned()))?;
    host.definition(RegistryKind::Animation, animation_id).map(|value| serde_json::from_value(value.clone())
        .map_err(|error| BridgeError::InvalidCommand(error.to_string()))).transpose()
}

/// Retrieve a validated particle type for the client particle-provider adapter.
pub fn entity_particle_definition(mod_id: &str, particle_id: &str) -> Result<Option<crate::entity_visual_runtime::CustomParticleDefinition>, BridgeError> {
    let hosts = HOSTS.lock().map_err(|_| BridgeError::RegistryPoisoned)?;
    let host = hosts.get(mod_id).ok_or_else(|| BridgeError::HostNotFound(mod_id.to_owned()))?;
    host.definition(RegistryKind::Particle, particle_id).map(|value| serde_json::from_value(value.clone())
        .map_err(|error| BridgeError::InvalidCommand(error.to_string()))).transpose()
}

/// Retrieve a validated sound event for the client audio adapter.
pub fn entity_sound_definition(mod_id: &str, sound_id: &str) -> Result<Option<crate::entity_visual_runtime::CustomSoundDefinition>, BridgeError> {
    let hosts = HOSTS.lock().map_err(|_| BridgeError::RegistryPoisoned)?;
    let host = hosts.get(mod_id).ok_or_else(|| BridgeError::HostNotFound(mod_id.to_owned()))?;
    host.definition(RegistryKind::Sound, sound_id).or_else(|| host.definition(RegistryKind::SoundEvent, sound_id))
        .map(|value| serde_json::from_value(value.clone()).map_err(|error| BridgeError::InvalidCommand(error.to_string()))).transpose()
}

/// Retrieve the validated model and animation bindings for one custom entity.
pub fn entity_visual_profile_definition(
    mod_id: &str, profile_id: &str,
) -> Result<Option<crate::entity_visual_runtime::EntityVisualProfile>, BridgeError> {
    let hosts = HOSTS.lock().map_err(|_| BridgeError::RegistryPoisoned)?;
    let host = hosts.get(mod_id).ok_or_else(|| BridgeError::HostNotFound(mod_id.to_owned()))?;
    host.definition(RegistryKind::EntityVisualProfile, profile_id).map(|value| serde_json::from_value(value.clone())
        .map_err(|error| BridgeError::InvalidCommand(error.to_string()))).transpose()
}

/// Sample the animation selected for an entity state into per-bone poses.
pub fn sample_entity_animation(
    mod_id: &str, profile_id: &str, state: &str, tick: f32,
) -> Result<Option<BTreeMap<String, crate::entity_visual_runtime::BonePose>>, BridgeError> {
    let hosts = HOSTS.lock().map_err(|_| BridgeError::RegistryPoisoned)?;
    let host = hosts.get(mod_id).ok_or_else(|| BridgeError::HostNotFound(mod_id.to_owned()))?;
    let Some(profile_value) = host.definition(RegistryKind::EntityVisualProfile, profile_id) else { return Ok(None); };
    let profile: crate::entity_visual_runtime::EntityVisualProfile = serde_json::from_value(profile_value.clone())
        .map_err(|error| BridgeError::InvalidCommand(error.to_string()))?;
    let Some(animation_id) = profile.animations.get(state) else { return Ok(None); };
    let Some(animation_value) = host.definition(RegistryKind::Animation, animation_id) else { return Ok(None); };
    let animation: crate::entity_visual_runtime::CustomEntityAnimation = serde_json::from_value(animation_value.clone())
        .map_err(|error| BridgeError::InvalidCommand(error.to_string()))?;
    Ok(Some(crate::entity_visual_runtime::evaluate_animation(&animation, tick)))
}

/// Resolve particle and sound effects configured for one entity lifecycle event.
pub fn entity_visual_effects(
    mod_id: &str, profile_id: &str, event: crate::entity_visual_runtime::EntityVisualEvent,
) -> Result<Option<Vec<crate::entity_visual_runtime::EntityVisualEffect>>, BridgeError> {
    let hosts = HOSTS.lock().map_err(|_| BridgeError::RegistryPoisoned)?;
    let host = hosts.get(mod_id).ok_or_else(|| BridgeError::HostNotFound(mod_id.to_owned()))?;
    let Some(value) = host.definition(RegistryKind::EntityVisualProfile, profile_id) else { return Ok(None); };
    let profile: crate::entity_visual_runtime::EntityVisualProfile = serde_json::from_value(value.clone())
        .map_err(|error| BridgeError::InvalidCommand(error.to_string()))?;
    Ok(Some(profile.effects_for(event)))
}

/// Typed Java world-generation data made available to the engine adapters after mod readiness.
#[derive(Clone, Debug, PartialEq)]
pub enum JavaWorldgenRegistration {
    Biome(crate::worldgen_runtime::JavaBiomeDefinition),
    Dimension(crate::worldgen_runtime::JavaDimensionDefinition),
    ChunkGenerator(crate::worldgen_runtime::JavaChunkGeneratorDefinition),
    OreFeature(crate::worldgen_runtime::JavaOreDefinition),
}

/// Return an owned snapshot of validated world-generation registrations from ready Java mods.
/// Registrations remain private while a mod is still starting, and failed/stopped mods are excluded.
pub fn java_worldgen_snapshot() -> Result<Vec<(String, JavaWorldgenRegistration)>, BridgeError> {
    let hosts = HOSTS.lock().map_err(|_| BridgeError::RegistryPoisoned)?;
    let mut snapshot = Vec::new();
    for (owner, host) in hosts.iter() {
        if host.state() != Lifecycle::Ready {
            continue;
        }
        for registration in host.registrations() {
            let typed = match registration.kind {
                RegistryKind::Biome => JavaWorldgenRegistration::Biome(
                    serde_json::from_value(registration.definition)
                        .map_err(|error| BridgeError::InvalidCommand(format!("invalid stored Java biome: {error}")))?,
                ),
                RegistryKind::Dimension | RegistryKind::DimensionType => JavaWorldgenRegistration::Dimension(
                    serde_json::from_value(registration.definition)
                        .map_err(|error| BridgeError::InvalidCommand(format!("invalid stored Java dimension: {error}")))?,
                ),
                RegistryKind::ChunkGenerator => JavaWorldgenRegistration::ChunkGenerator(
                    serde_json::from_value(registration.definition)
                        .map_err(|error| BridgeError::InvalidCommand(format!("invalid stored Java chunk generator: {error}")))?,
                ),
                RegistryKind::WorldgenFeature => JavaWorldgenRegistration::OreFeature(
                    serde_json::from_value(registration.definition)
                        .map_err(|error| BridgeError::InvalidCommand(format!("invalid stored Java ore feature: {error}")))?,
                ),
                _ => continue,
            };
            snapshot.push((owner.clone(), typed));
        }
    }
    Ok(snapshot)
}

/// End a Java mod's bridge session and discard its transient events.
pub fn stop_mod(mod_id: &str) -> bool {
    HOSTS.lock().map(|mut hosts| hosts.remove(mod_id).is_some()).unwrap_or(false)
}

/// Serialize the next event for a Java-side polling wrapper.
pub fn poll_guest_event_json(mod_id: &str) -> Result<Option<String>, BridgeError> {
    poll_guest_event(mod_id)?.map(|event| serde_json::to_string(&event)
        .map_err(|error| BridgeError::InvalidCommand(error.to_string()))).transpose()
}

#[cfg(test)]
mod registry_tests {
    use super::*;

    #[test]
    fn process_registry_starts_dispatches_and_stops_mod_sessions() {
        let id = format!("bridge{}", std::process::id());
        let _ = stop_mod(&id);
        start_mod(&id).unwrap();
        assert!(matches!(start_mod(&id), Err(BridgeError::AlreadyRunning(_))));
        command_mod(&id, br#"{"type":"subscribe","event":"minecraft:tick"}"#).unwrap();
        command_mod(&id, br#"{"type":"ready"}"#).unwrap();
        assert!(dispatch_mod_event(&id, "minecraft:tick", b"tick").unwrap());
        assert!(poll_guest_event(&id).unwrap().is_some());
        assert!(stop_mod(&id));
        assert!(matches!(poll_guest_event(&id), Err(BridgeError::HostNotFound(_))));
    }
}


#[cfg(test)]
mod java_worldgen_snapshot_tests {
    use super::*;

    fn test_host() -> BridgeHost {
        let mut host = BridgeHost::new("worldgen_test").unwrap();
        host.start().unwrap();
        host
    }

    #[test]
    fn readiness_rejects_unresolved_worldgen_references() {
        let mut host = test_host();
        host.registrations.insert(
            (RegistryKind::ChunkGenerator, "worldgen_test:terrain".into()),
            serde_json::json!({
                "id":"worldgen_test:terrain","kind":"flat","base_height":64,
                "surface_block":"worldgen_test:stone","subsurface_block":"worldgen_test:deepslate"
            }),
        );
        host.registrations.insert(
            (RegistryKind::Dimension, "worldgen_test:pocket".into()),
            serde_json::json!({
                "id":"worldgen_test:pocket","min_y":0,"height":256,"logical_height":256,
                "sea_level":64,"coordinate_scale":1.0,"has_skylight":true,"has_ceiling":false,
                "ambient_light":0.0,
                "biome_source":{"kind":"fixed","biome":"worldgen_test:missing_biome"},
                "generator":"worldgen_test:terrain"
            }),
        );
        assert!(matches!(
            host.validate_worldgen_dependencies(),
            Err(BridgeError::InvalidCommand(message)) if message.contains("missing Biome worldgen_test:missing_biome")
        ));
        host.registrations.insert(
            (RegistryKind::Biome, "worldgen_test:missing_biome".into()),
            serde_json::json!({"id":"worldgen_test:missing_biome"}),
        );
        assert!(matches!(
            host.validate_worldgen_dependencies(),
            Err(BridgeError::InvalidCommand(message)) if message.contains("missing Block worldgen_test:stone")
        ));
    }

    #[test]
    fn ready_java_worldgen_registrations_are_exported_as_owned_typed_data() {
        let id = format!("worldgen{}", std::process::id());
        let _ = stop_mod(&id);
        start_mod(&id).unwrap();
        let commands = [
            GuestCommand::Register {
                kind: RegistryKind::Block,
                id: format!("{id}:stone"),
                definition: serde_json::json!({"id":format!("{id}:stone")}),
            },
            GuestCommand::Register {
                kind: RegistryKind::Block,
                id: format!("{id}:deep_stone"),
                definition: serde_json::json!({"id":format!("{id}:deep_stone")}),
            },
            GuestCommand::Register {
                kind: RegistryKind::Block,
                id: format!("{id}:tin_ore_block"),
                definition: serde_json::json!({"id":format!("{id}:tin_ore_block")}),
            },
            GuestCommand::Register {
                kind: RegistryKind::Biome,
                id: format!("{id}:ashen"),
                definition: serde_json::json!({
                    "id":format!("{id}:ashen"),"temperature":0.2,"downfall":0.1,
                    "precipitation":false,"effects":{}
                }),
            },
            GuestCommand::Register {
                kind: RegistryKind::ChunkGenerator,
                id: format!("{id}:noise"),
                definition: serde_json::json!({
                    "id":format!("{id}:noise"),"kind":"noise","base_height":72,
                    "height_amplitude":20.0,"noise_scale":0.02,
                    "surface_block":format!("{id}:stone"),
                    "subsurface_block":format!("{id}:deep_stone")
                }),
            },
            GuestCommand::Register {
                kind: RegistryKind::Dimension,
                id: format!("{id}:underworld"),
                definition: serde_json::json!({
                    "id":format!("{id}:underworld"),"min_y":-64,"height":384,
                    "logical_height":384,"sea_level":32,"coordinate_scale":1.0,
                    "has_skylight":false,"has_ceiling":true,"ambient_light":0.1,
                    "biome_source":{"kind":"fixed","biome":format!("{id}:ashen")},
                    "generator":format!("{id}:noise")
                }),
            },
            GuestCommand::Register {
                kind: RegistryKind::WorldgenFeature,
                id: format!("{id}:tin_ore"),
                definition: serde_json::json!({
                    "id":format!("{id}:tin_ore"),"block":format!("{id}:tin_ore_block"),
                    "replaces":format!("{id}:stone"),"vein_size":8,
                    "attempts_per_chunk":6,"min_y":-32,"max_y":64,
                    "distribution":"triangular"
                }),
            },
        ];
        for command in commands {
            command_mod(&id, serde_json::to_string(&command).unwrap().as_bytes()).unwrap();
        }
        assert!(java_worldgen_snapshot().unwrap().iter().all(|(owner, _)| owner != &id));
        command_mod(&id, br#"{"type":"ready"}"#).unwrap();
        let snapshot = java_worldgen_snapshot().unwrap();
        let mine = snapshot.iter().filter(|(owner, _)| owner == &id).collect::<Vec<_>>();
        assert_eq!(mine.len(), 4);
        assert!(mine.iter().any(|(_, item)| matches!(item, JavaWorldgenRegistration::Biome(value) if value.id == format!("{id}:ashen"))));
        assert!(mine.iter().any(|(_, item)| matches!(item, JavaWorldgenRegistration::Dimension(value) if value.generator == format!("{id}:noise"))));
        assert!(mine.iter().any(|(_, item)| matches!(item, JavaWorldgenRegistration::ChunkGenerator(value) if value.id == format!("{id}:noise"))));
        assert!(mine.iter().any(|(_, item)| matches!(item, JavaWorldgenRegistration::OreFeature(value) if value.id == format!("{id}:tin_ore"))));
        assert!(stop_mod(&id));
    }
}
