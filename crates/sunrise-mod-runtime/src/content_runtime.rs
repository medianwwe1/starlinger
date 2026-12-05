//! Executable, engine-neutral content definitions used by the Java-to-Rust mod bridge.
//! The game adapter consumes the returned actions/results on its authoritative world thread.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

fn valid_id(id: &str, namespace: &str) -> bool {
    let Some((ns, path)) = id.split_once(':') else { return false };
    ns == namespace
        && !path.is_empty()
        && path.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-' | b'.' | b'/'))
}

fn finite_nonnegative(value: f32) -> bool {
    value.is_finite() && value >= 0.0
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct JavaBlockDefinition {
    pub id: String,
    #[serde(default = "default_hardness")]
    pub hardness: f32,
    #[serde(default)]
    pub blast_resistance: f32,
    #[serde(default)]
    pub luminance: u8,
    #[serde(default = "default_true")]
    pub solid: bool,
    #[serde(default)]
    pub replaceable: bool,
    #[serde(default)]
    pub behaviors: Vec<BlockBehavior>,
}
fn default_hardness() -> f32 { 1.5 }
fn default_true() -> bool { true }

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BlockEvent { Place, Break, Use, RandomTick, NeighborUpdate }

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct BlockBehavior {
    pub event: BlockEvent,
    #[serde(default)]
    pub actions: Vec<BlockAction>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum BlockAction {
    SetState { property: String, value: String },
    DropItem { item: String, count: u16 },
    DamageNearby { radius: f32, amount: f32 },
    EmitParticle { particle: String, count: u16 },
    PlaySound { sound: String, volume: f32, pitch: f32 },
    ScheduleTick { delay_ticks: u32 },
}

#[derive(Clone, Debug, PartialEq)]
pub struct BlockActionContext {
    pub event: BlockEvent,
}
impl JavaBlockDefinition {
    pub fn validate(&self, namespace: &str) -> Result<(), String> {
        if !valid_id(&self.id, namespace) { return Err("block id must belong to the registering mod".into()); }
        if !finite_nonnegative(self.hardness) || !finite_nonnegative(self.blast_resistance) {
            return Err("block hardness and blast resistance must be finite and non-negative".into());
        }
        if self.luminance > 15 { return Err("block luminance must be between 0 and 15".into()); }
        for behavior in &self.behaviors {
            if behavior.actions.len() > 64 { return Err("a block behavior may contain at most 64 actions".into()); }
            for action in &behavior.actions {
                match action {
                    BlockAction::SetState { property, value } if property.is_empty() || value.is_empty() =>
                        return Err("block state property and value cannot be empty".into()),
                    BlockAction::DropItem { item, count } if !valid_id(item, namespace) || *count == 0 =>
                        return Err("block drop must reference a mod-owned item and a positive count".into()),
                    BlockAction::DamageNearby { radius, amount } if !finite_nonnegative(*radius) || !finite_nonnegative(*amount) =>
                        return Err("block damage radius and amount must be finite and non-negative".into()),
                    BlockAction::EmitParticle { particle, count } if !valid_id(particle, namespace) || *count == 0 =>
                        return Err("block particle action must reference a mod-owned particle and positive count".into()),
                    BlockAction::PlaySound { sound, volume, pitch } if !valid_id(sound, namespace)
                        || !finite_nonnegative(*volume) || !finite_nonnegative(*pitch) =>
                        return Err("block sound action has an invalid sound, volume, or pitch".into()),
                    _ => {}
                }
            }
        }
        Ok(())
    }

    /// Resolve the actions for one real block event; the game adapter executes them in order.
    pub fn actions_for(&self, context: BlockActionContext) -> Vec<BlockAction> {
        self.behaviors.iter().filter(|behavior| behavior.event == context.event)
            .flat_map(|behavior| behavior.actions.iter().cloned()).collect()
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct JavaItemDefinition {
    pub id: String,
    #[serde(default = "default_stack_size")]
    pub max_stack: u8,
    #[serde(default)]
    pub durability: Option<u32>,
    #[serde(default)]
    pub attack_damage: f32,
    #[serde(default)]
    pub attack_speed: f32,
    #[serde(default)]
    pub use_behavior: ItemUseBehavior,
}
fn default_stack_size() -> u8 { 64 }

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ItemUseBehavior {
    #[default]
    None,
    PlaceBlock { block: String },
    Consume { duration_ticks: u32 },
    ShootProjectile { projectile: String, speed: f32 },
}
impl JavaItemDefinition {
    pub fn validate(&self, namespace: &str) -> Result<(), String> {
        if !valid_id(&self.id, namespace) { return Err("item id must belong to the registering mod".into()); }
        if self.max_stack == 0 || self.max_stack > 99 { return Err("item max_stack must be between 1 and 99".into()); }
        if self.durability == Some(0) { return Err("item durability must be positive when present".into()); }
        if !finite_nonnegative(self.attack_damage) || !self.attack_speed.is_finite() {
            return Err("item attack attributes must be finite and non-negative damage".into());
        }
        match &self.use_behavior {
            ItemUseBehavior::PlaceBlock { block } if !valid_id(block, namespace) =>
                Err("item placement must reference a mod-owned block".into()),
            ItemUseBehavior::ShootProjectile { projectile, speed } if !valid_id(projectile, namespace) || !speed.is_finite() || *speed <= 0.0 =>
                Err("projectile item use requires a mod-owned projectile and positive finite speed".into()),
            _ => Ok(()),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct Ingredient {
    pub item: String,
    pub count: u16,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct JavaRecipeDefinition {
    pub id: String,
    #[serde(default)]
    pub shapeless: bool,
    pub ingredients: Vec<Ingredient>,
    pub output: Ingredient,
}
impl JavaRecipeDefinition {
    pub fn validate(&self, namespace: &str) -> Result<(), String> {
        if !valid_id(&self.id, namespace) { return Err("recipe id must belong to the registering mod".into()); }
        if self.ingredients.is_empty() || self.ingredients.len() > 64
            || self.ingredients.iter().any(|i| !valid_id(&i.item, namespace) || i.count == 0)
            || !valid_id(&self.output.item, namespace) || self.output.count == 0 {
            return Err("recipe requires valid mod-owned ingredients and a positive output".into());
        }
        if self.shapeless {
            let mut seen = std::collections::BTreeSet::new();
            if self.ingredients.iter().any(|i| !seen.insert(&i.item)) {
                return Err("shapeless recipes must combine duplicate item counts into one ingredient".into());
            }
        }
        Ok(())
    }

    /// Exact shapeless inventory matching; shaped recipes require a future grid-pattern adapter.
    pub fn matches_shapeless(&self, inventory: &BTreeMap<String, u16>) -> bool {
        if !self.shapeless { return false; }
        let required: BTreeMap<_, _> = self.ingredients.iter()
            .map(|ingredient| (ingredient.item.as_str(), ingredient.count)).collect();
        inventory.len() == required.len() && required.iter().all(|(id, count)| inventory.get(*id) == Some(count))
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct LootEntry {
    pub item: String,
    pub weight: u32,
    pub min_count: u16,
    pub max_count: u16,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct LootPool {
    pub rolls: u16,
    pub entries: Vec<LootEntry>,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct JavaLootTableDefinition {
    pub id: String,
    pub pools: Vec<LootPool>,
}
impl JavaLootTableDefinition {
    pub fn validate(&self, namespace: &str) -> Result<(), String> {
        if !valid_id(&self.id, namespace) { return Err("loot table id must belong to the registering mod".into()); }
        if self.pools.is_empty() || self.pools.len() > 64 { return Err("loot table must contain 1 to 64 pools".into()); }
        for pool in &self.pools {
            let total_weight: u64 = pool.entries.iter().map(|entry| u64::from(entry.weight)).sum();
            if pool.rolls == 0 || pool.entries.is_empty() || total_weight == 0
                || pool.entries.iter().any(|entry| !valid_id(&entry.item, namespace)
                    || entry.weight == 0 || entry.min_count == 0 || entry.min_count > entry.max_count) {
                return Err("loot pool has invalid rolls, weights, item ids, or count bounds".into());
            }
        }
        Ok(())
    }

    /// Deterministic weighted loot generation. The game supplies a per-event seed.
    pub fn roll(&self, mut seed: u64) -> BTreeMap<String, u32> {
        let mut output = BTreeMap::new();
        for pool in &self.pools {
            let total: u64 = pool.entries.iter().map(|entry| u64::from(entry.weight)).sum();
            for _ in 0..pool.rolls {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                let mut choice = (seed >> 32) % total;
                let entry = pool.entries.iter().find(|entry| {
                    if choice < u64::from(entry.weight) { true } else {
                        choice -= u64::from(entry.weight); false
                    }
                }).expect("validated loot pool has a weighted entry");
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                let range = u64::from(entry.max_count - entry.min_count) + 1;
                let count = u32::from(entry.min_count) + ((seed >> 32) % range) as u32;
                *output.entry(entry.item.clone()).or_insert(0) += count;
            }
        }
        output
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn block_behaviors_execute_matching_events_in_registration_order() {
        let block = JavaBlockDefinition {
            id: "example:lamp".into(), hardness: 1.0, blast_resistance: 2.0, luminance: 12,
            solid: true, replaceable: false,
            behaviors: vec![
                BlockBehavior { event: BlockEvent::Use, actions: vec![BlockAction::SetState { property: "lit".into(), value: "true".into() }] },
                BlockBehavior { event: BlockEvent::Break, actions: vec![BlockAction::DropItem { item: "example:shard".into(), count: 2 }] },
            ],
        };
        block.validate("example").unwrap();
        assert_eq!(block.actions_for(BlockActionContext { event: BlockEvent::Use }),
            vec![BlockAction::SetState { property: "lit".into(), value: "true".into() }]);
        assert!(block.actions_for(BlockActionContext { event: BlockEvent::Place }).is_empty());
    }

    #[test]
    fn item_definitions_validate_weapon_and_use_properties() {
        let item = JavaItemDefinition {
            id: "example:blade".into(), max_stack: 1, durability: Some(500),
            attack_damage: 8.0, attack_speed: 1.6, use_behavior: ItemUseBehavior::None,
        };
        item.validate("example").unwrap();
        let mut invalid = item;
        invalid.max_stack = 0;
        assert!(invalid.validate("example").is_err());
    }

    #[test]
    fn shapeless_recipe_matches_exact_inventory() {
        let recipe = JavaRecipeDefinition {
            id: "example:alloy".into(), shapeless: true,
            ingredients: vec![
                Ingredient { item: "example:ore".into(), count: 2 },
                Ingredient { item: "example:coal".into(), count: 1 },
            ],
            output: Ingredient { item: "example:alloy".into(), count: 1 },
        };
        recipe.validate("example").unwrap();
        assert!(recipe.matches_shapeless(&BTreeMap::from([
            ("example:ore".into(), 2), ("example:coal".into(), 1),
        ])));
        assert!(!recipe.matches_shapeless(&BTreeMap::from([("example:ore".into(), 2)])));
    }

    #[test]
    fn loot_rolls_are_weighted_deterministic_and_bounded() {
        let table = JavaLootTableDefinition {
            id: "example:ore_drops".into(),
            pools: vec![LootPool { rolls: 4, entries: vec![
                LootEntry { item: "example:nugget".into(), weight: 3, min_count: 1, max_count: 2 },
                LootEntry { item: "example:gem".into(), weight: 1, min_count: 1, max_count: 1 },
            ] }],
        };
        table.validate("example").unwrap();
        let first = table.roll(1234);
        assert_eq!(first, table.roll(1234));
        assert!(first.values().sum::<u32>() >= 4 && first.values().sum::<u32>() <= 8);
    }
}
