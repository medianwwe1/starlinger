//! Validated custom entity models, skeletal animation, particles and sounds.
//!
//! Model geometry and animation poses are deterministic inputs for the client renderer. The
//! runtime deliberately keeps rendering/audio device ownership in the client adapter.
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

fn valid_id(id: &str, namespace: &str) -> bool {
    let Some((ns, path)) = id.split_once(':') else { return false };
    ns == namespace && !path.is_empty() && path.bytes().all(|b| {
        b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-' | b'.' | b'/')
    })
}
fn finite3(v: [f32; 3]) -> bool { v.iter().all(|x| x.is_finite()) }
fn in_range(v: f32, min: f32, max: f32) -> bool { v.is_finite() && (min..=max).contains(&v) }

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct CustomEntityModel {
    pub id: String,
    pub texture: String,
    #[serde(default = "default_texture_width")]
    pub texture_width: u16,
    #[serde(default = "default_texture_height")]
    pub texture_height: u16,
    pub bones: Vec<ModelBone>,
}
fn default_texture_width() -> u16 { 64 }
fn default_texture_height() -> u16 { 64 }

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct ModelBone {
    pub name: String,
    #[serde(default)]
    pub parent: Option<String>,
    #[serde(default)]
    pub pivot: [f32; 3],
    pub cuboids: Vec<ModelCuboid>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct ModelCuboid {
    pub origin: [f32; 3],
    pub size: [f32; 3],
    pub uv: [u16; 2],
    #[serde(default)]
    pub inflate: f32,
}

impl CustomEntityModel {
    pub fn validate(&self, namespace: &str) -> Result<(), String> {
        if !valid_id(&self.id, namespace) || !valid_id(&self.texture, namespace) {
            return Err("model and texture ids must belong to the registering mod".into());
        }
        if self.texture_width == 0 || self.texture_height == 0 || self.texture_width > 4096 || self.texture_height > 4096 {
            return Err("model texture dimensions must be between 1 and 4096".into());
        }
        if self.bones.is_empty() || self.bones.len() > 256 {
            return Err("model must contain between 1 and 256 bones".into());
        }
        let mut names = BTreeSet::new();
        for bone in &self.bones {
            if bone.name.is_empty() || bone.name.len() > 64 || !bone.name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') || !names.insert(bone.name.as_str()) {
                return Err(format!("invalid or duplicate model bone name: {}", bone.name));
            }
            if !finite3(bone.pivot) || bone.cuboids.is_empty() || bone.cuboids.len() > 128 {
                return Err(format!("bone {} has an invalid pivot or cuboid count", bone.name));
            }
            for cuboid in &bone.cuboids {
                if !finite3(cuboid.origin) || !finite3(cuboid.size)
                    || cuboid.size.iter().any(|v| *v <= 0.0 || *v > 128.0)
                    || !in_range(cuboid.inflate, -16.0, 16.0)
                    || u32::from(cuboid.uv[0]) >= u32::from(self.texture_width)
                    || u32::from(cuboid.uv[1]) >= u32::from(self.texture_height) {
                    return Err(format!("bone {} contains invalid cuboid geometry or UV coordinates", bone.name));
                }
            }
        }
        for bone in &self.bones {
            if let Some(parent) = &bone.parent {
                if parent == &bone.name || !names.contains(parent.as_str()) {
                    return Err(format!("bone {} references a missing or self parent", bone.name));
                }
                let mut seen = BTreeSet::from([bone.name.as_str()]);
                let mut cursor = Some(parent.as_str());
                while let Some(name) = cursor {
                    if !seen.insert(name) { return Err(format!("model bone hierarchy contains a cycle at {name}")); }
                    cursor = self.bones.iter().find(|candidate| candidate.name == name).and_then(|candidate| candidate.parent.as_deref());
                }
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct CustomEntityAnimation {
    pub id: String,
    pub model: String,
    pub duration_ticks: f32,
    #[serde(default)]
    pub looping: bool,
    pub tracks: Vec<BoneAnimationTrack>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct BoneAnimationTrack {
    pub bone: String,
    pub keyframes: Vec<AnimationKeyframe>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
pub struct AnimationKeyframe {
    pub time: f32,
    #[serde(default)]
    pub translation: [f32; 3],
    #[serde(default)]
    pub rotation: [f32; 3],
    #[serde(default = "unit_scale")]
    pub scale: [f32; 3],
}
fn unit_scale() -> [f32; 3] { [1.0; 3] }

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BonePose {
    pub translation: [f32; 3],
    pub rotation: [f32; 3],
    pub scale: [f32; 3],
}
impl Default for BonePose {
    fn default() -> Self { Self { translation: [0.0; 3], rotation: [0.0; 3], scale: [1.0; 3] } }
}

impl CustomEntityAnimation {
    pub fn validate(&self, namespace: &str, model: &CustomEntityModel) -> Result<(), String> {
        if !valid_id(&self.id, namespace) || self.model != model.id { return Err("animation id or model reference is invalid".into()); }
        if !in_range(self.duration_ticks, 0.001, 1_000_000.0) || self.tracks.is_empty() || self.tracks.len() > model.bones.len() {
            return Err("animation duration or track count is invalid".into());
        }
        let model_bones: BTreeSet<&str> = model.bones.iter().map(|b| b.name.as_str()).collect();
        let mut tracks = BTreeSet::new();
        for track in &self.tracks {
            if !model_bones.contains(track.bone.as_str()) || !tracks.insert(track.bone.as_str()) || track.keyframes.is_empty() || track.keyframes.len() > 4096 {
                return Err(format!("animation has an unknown bone or invalid keyframes for {}", track.bone));
            }
            let mut previous = -1.0_f32;
            for frame in &track.keyframes {
                if !in_range(frame.time, 0.0, self.duration_ticks) || frame.time < previous
                    || !finite3(frame.translation) || !finite3(frame.rotation) || !finite3(frame.scale)
                    || frame.scale.iter().any(|v| !in_range(*v, 0.001, 64.0)) {
                    return Err(format!("animation track {} contains an invalid keyframe", track.bone));
                }
                previous = frame.time;
            }
        }
        Ok(())
    }

    /// Evaluate a track at a tick, interpolating translation, Euler rotation and scale.
    pub fn sample_bone(&self, bone: &str, tick: f32) -> Option<BonePose> {
        if !tick.is_finite() { return None; }
        let track = self.tracks.iter().find(|track| track.bone == bone)?;
        let time = if self.looping { tick.rem_euclid(self.duration_ticks) } else { tick.clamp(0.0, self.duration_ticks) };
        let first = *track.keyframes.first()?;
        if time <= first.time {
            return Some(BonePose { translation: first.translation, rotation: first.rotation, scale: first.scale });
        }
        for pair in track.keyframes.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            if time <= b.time {
                let span = b.time - a.time;
                let t = if span <= f32::EPSILON { 1.0 } else { ((time - a.time) / span).clamp(0.0, 1.0) };
                return Some(interpolate_pose(a, b, t));
            }
        }
        let last = *track.keyframes.last()?;
        Some(BonePose { translation: last.translation, rotation: last.rotation, scale: last.scale })
    }
}
fn interpolate_pose(a: AnimationKeyframe, b: AnimationKeyframe, t: f32) -> BonePose {
    let mix = |left: [f32; 3], right: [f32; 3]| std::array::from_fn(|i| left[i] + (right[i] - left[i]) * t);
    BonePose { translation: mix(a.translation, b.translation), rotation: mix(a.rotation, b.rotation), scale: mix(a.scale, b.scale) }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct CustomParticleDefinition {
    pub id: String,
    #[serde(default = "default_particle_lifetime")]
    pub lifetime_ticks: u16,
    #[serde(default)]
    pub gravity: f32,
    #[serde(default = "default_particle_speed")]
    pub max_speed: f32,
    #[serde(default)]
    pub color: u32,
    #[serde(default)]
    pub collision: bool,
}
fn default_particle_lifetime() -> u16 { 20 }
fn default_particle_speed() -> f32 { 1.0 }
impl CustomParticleDefinition {
    pub fn validate(&self, namespace: &str) -> Result<(), String> {
        if !valid_id(&self.id, namespace) { return Err("particle id must belong to the registering mod".into()); }
        if self.lifetime_ticks == 0 || self.lifetime_ticks > 72000 || !in_range(self.gravity, -16.0, 16.0)
            || !in_range(self.max_speed, 0.0, 64.0) || self.color > 0xFFFFFF {
            return Err("particle lifetime, gravity, speed or RGB color is invalid".into());
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct CustomSoundDefinition {
    pub id: String,
    pub asset: String,
    #[serde(default)]
    pub category: SoundCategory,
    #[serde(default = "default_volume")]
    pub volume: f32,
    #[serde(default = "default_pitch")]
    pub pitch: f32,
    #[serde(default = "default_distance")]
    pub distance: f32,
}
fn default_volume() -> f32 { 1.0 }
fn default_pitch() -> f32 { 1.0 }
fn default_distance() -> f32 { 16.0 }
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SoundCategory { Master, Music, Record, Weather, Block, #[default] Hostile, Neutral, Player, Ambient, Voice }
impl CustomSoundDefinition {
    pub fn validate(&self, namespace: &str) -> Result<(), String> {
        if !valid_id(&self.id, namespace) || !valid_id(&self.asset, namespace) {
            return Err("sound event and asset ids must belong to the registering mod".into());
        }
        if !in_range(self.volume, 0.0, 16.0) || !in_range(self.pitch, 0.01, 4.0) || !in_range(self.distance, 0.0, 4096.0) {
            return Err("sound volume, pitch or distance is out of range".into());
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum EntityVisualEvent { Spawn, Idle, Step, Hurt, Attack, Death }

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EntityVisualEffect {
    Particle { id: String, count: u8 },
    Sound { id: String },
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct EntityVisualBinding {
    pub event: EntityVisualEvent,
    pub effects: Vec<EntityVisualEffect>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct EntityVisualProfile {
    pub id: String,
    pub entity: String,
    pub model: String,
    #[serde(default)]
    pub animations: BTreeMap<String, String>,
    #[serde(default)]
    pub bindings: Vec<EntityVisualBinding>,
}
impl EntityVisualProfile {
    pub fn validate(&self, namespace: &str, model: &CustomEntityModel, animations: &BTreeMap<String, String>,
        particles: &BTreeSet<String>, sounds: &BTreeSet<String>) -> Result<(), String> {
        if !valid_id(&self.id, namespace) || !valid_id(&self.entity, namespace) || self.model != model.id {
            return Err("visual profile id, entity or model reference is invalid".into());
        }
        for (state, animation) in &self.animations {
            if state.is_empty() || animations.get(animation).is_none_or(|model_id| model_id != &self.model) {
                return Err(format!("visual profile references missing animation {animation}"));
            }
        }
        for binding in &self.bindings {
            if binding.effects.len() > 32 { return Err("visual event has too many effects".into()); }
            for effect in &binding.effects {
                match effect {
                    EntityVisualEffect::Particle { id, count } if !particles.contains(id.as_str()) || *count == 0 || *count > 64 =>
                        return Err(format!("visual event references invalid particle {id}")),
                    EntityVisualEffect::Sound { id } if !sounds.contains(id.as_str()) =>
                        return Err(format!("visual event references missing sound {id}")),
                    _ => {}
                }
            }
        }
        Ok(())
    }

    pub fn effects_for(&self, event: EntityVisualEvent) -> Vec<EntityVisualEffect> {
        self.bindings.iter().filter(|binding| binding.event == event)
            .flat_map(|binding| binding.effects.iter().cloned()).collect()
    }
}

/// Evaluate all animation tracks into a stable bone-name map for a renderer adapter.
pub fn evaluate_animation(animation: &CustomEntityAnimation, tick: f32) -> BTreeMap<String, BonePose> {
    animation.tracks.iter().filter_map(|track| {
        animation.sample_bone(&track.bone, tick).map(|pose| (track.bone.clone(), pose))
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn model() -> CustomEntityModel {
        CustomEntityModel {
            id: "example:brute_model".into(), texture: "example:textures/entity/brute".into(),
            texture_width: 64, texture_height: 64,
            bones: vec![
                ModelBone { name: "root".into(), parent: None, pivot: [0.0; 3], cuboids: vec![ModelCuboid { origin: [-4.0, 0.0, -2.0], size: [8.0, 12.0, 4.0], uv: [0, 0], inflate: 0.0 }] },
                ModelBone { name: "head".into(), parent: Some("root".into()), pivot: [0.0, 12.0, 0.0], cuboids: vec![ModelCuboid { origin: [-4.0, 0.0, -4.0], size: [8.0, 8.0, 8.0], uv: [0, 16], inflate: 0.0 }] },
            ],
        }
    }
    #[test]
    fn validates_hierarchical_models_and_rejects_bad_geometry() {
        let m = model(); assert!(m.validate("example").is_ok());
        let mut bad = m.clone(); bad.bones[1].parent = Some("missing".into()); assert!(bad.validate("example").is_err());
        let mut cycle = m.clone(); cycle.bones[0].parent = Some("head".into()); assert!(cycle.validate("example").is_err());
        let mut geometry = m; geometry.bones[0].cuboids[0].size[0] = 0.0; assert!(geometry.validate("example").is_err());
    }
    #[test]
    fn samples_animation_tracks_with_interpolation_and_looping() {
        let m = model();
        let animation = CustomEntityAnimation {
            id: "example:walk".into(), model: "example:brute_model".into(), duration_ticks: 10.0, looping: true,
            tracks: vec![BoneAnimationTrack { bone: "head".into(), keyframes: vec![
                AnimationKeyframe { time: 0.0, translation: [0.0; 3], rotation: [0.0; 3], scale: [1.0; 3] },
                AnimationKeyframe { time: 10.0, translation: [0.0, 2.0, 0.0], rotation: [0.0, 30.0, 0.0], scale: [1.0; 3] },
            ]}],
        };
        animation.validate("example", &m).unwrap();
        let pose = animation.sample_bone("head", 5.0).unwrap();
        assert_eq!(pose.translation, [0.0, 1.0, 0.0]);
        assert_eq!(pose.rotation, [0.0, 15.0, 0.0]);
        assert_eq!(animation.sample_bone("head", 15.0), animation.sample_bone("head", 5.0));
        assert_eq!(evaluate_animation(&animation, 5.0).len(), 1);
    }
    #[test]
    fn validates_particles_sounds_and_visual_event_bindings() {
        let particle = CustomParticleDefinition { id: "example:spark".into(), lifetime_ticks: 24, gravity: 0.1, max_speed: 2.0, color: 0xFFAA33, collision: true };
        let sound = CustomSoundDefinition { id: "example:roar".into(), asset: "example:entity/roar".into(), category: SoundCategory::Hostile, volume: 1.0, pitch: 0.9, distance: 32.0 };
        particle.validate("example").unwrap(); sound.validate("example").unwrap();
        let m = model();
        let animation = CustomEntityAnimation { id: "example:idle".into(), model: "example:brute_model".into(), duration_ticks: 20.0, looping: true, tracks: vec![BoneAnimationTrack { bone: "root".into(), keyframes: vec![AnimationKeyframe { time: 0.0, translation: [0.0; 3], rotation: [0.0; 3], scale: [1.0; 3] }] }] };
        animation.validate("example", &m).unwrap();
        let profile = EntityVisualProfile {
            id: "example:brute_visual".into(), entity: "example:brute".into(), model: m.id.clone(),
            animations: BTreeMap::from([("idle".into(), animation.id.clone())]),
            bindings: vec![EntityVisualBinding { event: EntityVisualEvent::Hurt, effects: vec![
                EntityVisualEffect::Particle { id: particle.id.clone(), count: 4 },
                EntityVisualEffect::Sound { id: sound.id.clone() },
            ]}],
        };
        profile.validate("example", &m, &BTreeMap::from([(animation.id.clone(), animation.model.clone())]), &BTreeSet::from([particle.id]), &BTreeSet::from([sound.id])).unwrap();
        assert_eq!(profile.effects_for(EntityVisualEvent::Hurt).len(), 2);
    }
}
