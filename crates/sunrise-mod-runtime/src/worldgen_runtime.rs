//! Validated Java world-generation definitions and deterministic placement helpers.
use serde::{Deserialize, Serialize};

fn valid_resource_id(id: &str) -> bool {
    let Some((namespace, path)) = id.split_once(':') else { return false };
    !namespace.is_empty()
        && namespace.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-' | b'.'))
        && !path.is_empty()
        && path.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-' | b'.' | b'/'))
}

fn valid_id(id: &str, ns: &str) -> bool {
    id.split_once(':').is_some_and(|(namespace, _)| namespace == ns) && valid_resource_id(id)
}
fn finite(v:f32,min:f32,max:f32)->bool { v.is_finite() && (min..=max).contains(&v) }

#[derive(Clone,Debug,Deserialize,Serialize,PartialEq)]
pub struct JavaBiomeDefinition { pub id:String, #[serde(default="temp")] pub temperature:f32, #[serde(default="rain")] pub downfall:f32, #[serde(default)] pub precipitation:bool, #[serde(default)] pub effects:BiomeEffects }
fn temp()->f32{0.8} fn rain()->f32{0.4}
#[derive(Clone,Debug,Default,Deserialize,Serialize,PartialEq,Eq)]
pub struct BiomeEffects { #[serde(default)] pub fog_color:u32, #[serde(default)] pub sky_color:u32, #[serde(default)] pub water_color:u32, #[serde(default)] pub water_fog_color:u32 }
impl JavaBiomeDefinition { pub fn validate(&self,ns:&str)->Result<(),String>{
    if !valid_id(&self.id,ns){return Err("biome id must belong to the registering mod".into())}
    if !finite(self.temperature,-2.0,2.0)||!finite(self.downfall,0.0,1.0){return Err("biome temperature must be -2..2 and downfall 0..1".into())}
    if [self.effects.fog_color,self.effects.sky_color,self.effects.water_color,self.effects.water_fog_color].iter().any(|c|*c>0xFFFFFF){return Err("biome colors must be 24-bit RGB".into())} Ok(())
}}

#[derive(Clone,Debug,Deserialize,Serialize,PartialEq,Eq)]
#[serde(tag="kind",rename_all="snake_case")]
pub enum BiomeSourceDefinition { Fixed{biome:String}, Checkerboard{biomes:Vec<String>,scale:u8}, MultiNoise{biomes:Vec<String>} }
#[derive(Clone,Debug,Deserialize,Serialize,PartialEq)]
pub struct JavaDimensionDefinition {
    pub id:String, #[serde(default)] pub min_y:i32, #[serde(default="height")] pub height:u32,
    #[serde(default="height")] pub logical_height:u32, #[serde(default="sea")] pub sea_level:i32,
    #[serde(default="scale")] pub coordinate_scale:f64, #[serde(default="yes")] pub has_skylight:bool,
    #[serde(default)] pub has_ceiling:bool, #[serde(default)] pub ambient_light:f32,
    pub biome_source:BiomeSourceDefinition, pub generator:String
}
fn height()->u32{384} fn sea()->i32{63} fn scale()->f64{1.0} fn yes()->bool{true}
impl JavaDimensionDefinition { pub fn validate(&self,ns:&str)->Result<(),String>{
    if !valid_id(&self.id,ns){return Err("dimension id must belong to the registering mod".into())}
    let top=i64::from(self.min_y)+i64::from(self.height);
    if self.height==0||self.height>4096||self.height%16!=0||self.logical_height==0||self.logical_height>self.height||self.min_y%16!=0||top>i64::from(i32::MAX)||self.sea_level<self.min_y||i64::from(self.sea_level)>=top{return Err("dimension vertical bounds or sea level are invalid".into())}
    if !self.coordinate_scale.is_finite()||self.coordinate_scale<=0.0||!finite(self.ambient_light,0.0,1.0){return Err("dimension coordinate scale or ambient light is invalid".into())}
    if !valid_id(&self.generator,ns){return Err("dimension generator must reference a mod-owned generator".into())}
    let biomes:Vec<&String>=match &self.biome_source{BiomeSourceDefinition::Fixed{biome}=>vec![biome],BiomeSourceDefinition::Checkerboard{biomes,scale}=>{if *scale>8{return Err("checkerboard scale must be 0..8".into())}biomes.iter().collect()},BiomeSourceDefinition::MultiNoise{biomes}=>biomes.iter().collect()};
    if biomes.is_empty()||biomes.iter().any(|b|!valid_resource_id(b)){return Err("dimension biome source requires mod-owned biome ids".into())} Ok(())
}}

#[derive(Clone,Copy,Debug,Deserialize,Serialize,PartialEq,Eq)]
#[serde(rename_all="snake_case")]
pub enum GeneratorKind{Noise,Flat,Void}
#[derive(Clone,Debug,Deserialize,Serialize,PartialEq)]
pub struct JavaChunkGeneratorDefinition { pub id:String,pub kind:GeneratorKind,#[serde(default="base")]pub base_height:i32,#[serde(default="amp")]pub height_amplitude:f32,#[serde(default="freq")]pub noise_scale:f32,pub surface_block:String,pub subsurface_block:String }
fn base()->i32{64} fn amp()->f32{24.0} fn freq()->f32{0.015}
impl JavaChunkGeneratorDefinition { pub fn validate(&self,ns:&str)->Result<(),String>{
    if !valid_id(&self.id,ns){return Err("chunk generator id must belong to the registering mod".into())}
    if !valid_resource_id(&self.surface_block)||!valid_resource_id(&self.subsurface_block){return Err("generator blocks must be mod-owned block ids".into())}
    if !finite(self.height_amplitude,0.0,512.0)||!finite(self.noise_scale,0.0001,1.0){return Err("generator amplitude or noise scale is out of range".into())} Ok(())
}
pub fn sample_height(&self,x:i32,z:i32,seed:i64)->i32{
    match self.kind{GeneratorKind::Void=>i32::MIN,GeneratorKind::Flat=>self.base_height,GeneratorKind::Noise=>{
        let fx=x as f32*self.noise_scale;let fz=z as f32*self.noise_scale;
        let ix=fx.floor() as i32;let iz=fz.floor() as i32;let tx=smooth(fx-fx.floor());let tz=smooth(fz-fz.floor());
        let v=|a,b|{let mut h=(a as u32 as u64)|((b as u32 as u64)<<32);h^=seed as u64;h=h.wrapping_add(0x9E3779B97F4A7C15);h=(h^(h>>30)).wrapping_mul(0xBF58476D1CE4E5B9);h=(h^(h>>27)).wrapping_mul(0x94D049BB133111EB);(((h^(h>>31))>>40) as f32/16_777_215.0)*2.0-1.0};
        let a=v(ix,iz)*(1.0-tx)+v(ix+1,iz)*tx;let b=v(ix,iz+1)*(1.0-tx)+v(ix+1,iz+1)*tx;
        self.base_height+(((a*(1.0-tz)+b*tz)*self.height_amplitude).round() as i32)
    }}
}}
fn smooth(t:f32)->f32{t*t*(3.0-2.0*t)}

#[derive(Clone,Copy,Debug,Deserialize,Serialize,PartialEq,Eq)]
#[serde(rename_all="snake_case")]
pub enum OreDistribution{Uniform,Triangular}
#[derive(Clone,Debug,Deserialize,Serialize,PartialEq,Eq)]
pub struct JavaOreDefinition{pub id:String,pub block:String,pub replaces:String,pub vein_size:u8,pub attempts_per_chunk:u8,pub min_y:i32,pub max_y:i32,pub distribution:OreDistribution}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct OrePosition{pub x:i32,pub y:i32,pub z:i32}
impl JavaOreDefinition{
 pub fn validate(&self,ns:&str)->Result<(),String>{if !valid_id(&self.id,ns){return Err("ore feature id must belong to the registering mod".into())}if !valid_id(&self.block,ns)||!valid_resource_id(&self.replaces){return Err("ore block ids must belong to the registering mod".into())}if self.vein_size==0||self.vein_size>64||self.attempts_per_chunk>64||self.min_y>=self.max_y{return Err("ore size, attempts, or vertical bounds are invalid".into())}Ok(())}
 pub fn placements(&self,cx:i32,cz:i32,seed:i64)->Vec<OrePosition>{let span=(i64::from(self.max_y)-i64::from(self.min_y)) as u64;(0..self.attempts_per_chunk).map(|i|{let mut h=(cx.wrapping_mul(67).wrapping_add(i as i32) as u32 as u64)|((cz.wrapping_mul(67).wrapping_sub(i as i32) as u32 as u64)<<32);h^=(seed as u64)^(self.id.len() as u64);h=h.wrapping_mul(0x9E3779B97F4A7C15);let a=(h>>16)%span;let b=(h>>32)%span;let y=match self.distribution{OreDistribution::Uniform=>a,OreDistribution::Triangular=>(a+b)/2};OrePosition{x:cx.saturating_mul(16)+((h>>8)&15) as i32,y:self.min_y+y as i32,z:cz.saturating_mul(16)+((h>>24)&15) as i32}}).collect()}
}

#[derive(Clone,Debug,Deserialize,Serialize,PartialEq,Eq)]
pub struct JavaStructureDefinition{pub id:String,pub biome:String,pub spacing:u8,pub separation:u8,pub salt:u32,pub min_y:i32,pub max_y:i32}
impl JavaStructureDefinition{
 pub fn validate(&self,ns:&str)->Result<(),String>{if !valid_id(&self.id,ns)||!valid_id(&self.biome,ns){return Err("structure and biome ids must belong to the registering mod".into())}if self.spacing==0||self.spacing>64||self.separation>=self.spacing||self.min_y>=self.max_y{return Err("structure spacing, separation, or vertical bounds are invalid".into())}Ok(())}
 pub fn region_candidate(&self,rx:i32,rz:i32,seed:i64)->Option<[i32;2]>{let span=u64::from(self.spacing-self.separation);let mut h=(rx as u32 as u64)|((rz as u32 as u64)<<32);h^=(seed as u64)^(u64::from(self.salt));h=h.wrapping_mul(0x9E3779B97F4A7C15);if h%u64::from(self.spacing)>=span{return None}Some([rx.saturating_mul(i32::from(self.spacing))+((h>>16)%span) as i32,rz.saturating_mul(i32::from(self.spacing))+((h>>32)%span) as i32])}
}

#[cfg(test)]
mod tests{
 use super::*;
 #[test]fn biome_dimension_validation(){let b=JavaBiomeDefinition{id:"example:ashen".into(),temperature:0.2,downfall:0.1,precipitation:false,effects:BiomeEffects::default()};b.validate("example").unwrap();let d=JavaDimensionDefinition{id:"example:underworld".into(),min_y:-64,height:384,logical_height:384,sea_level:32,coordinate_scale:1.0,has_skylight:false,has_ceiling:true,ambient_light:0.1,biome_source:BiomeSourceDefinition::Fixed{biome:b.id},generator:"example:noise".into()};d.validate("example").unwrap();let mut bad=d;bad.height=40;assert!(bad.validate("example").is_err());}
 #[test]fn generator_sampling_is_stable_and_kind_specific(){let mut g=JavaChunkGeneratorDefinition{id:"example:noise".into(),kind:GeneratorKind::Noise,base_height:80,height_amplitude:30.0,noise_scale:0.02,surface_block:"example:stone".into(),subsurface_block:"example:deep_stone".into()};g.validate("example").unwrap();assert_eq!(g.sample_height(10,20,99),g.sample_height(10,20,99));g.kind=GeneratorKind::Flat;assert_eq!(g.sample_height(10,20,99),80);g.kind=GeneratorKind::Void;assert_eq!(g.sample_height(10,20,99),i32::MIN);}
 #[test]fn worldgen_references_accept_vanilla_registry_entries(){let generator=JavaChunkGeneratorDefinition{id:"example:terrain".into(),kind:GeneratorKind::Flat,base_height:64,height_amplitude:0.0,noise_scale:0.015,surface_block:"minecraft:stone".into(),subsurface_block:"minecraft:deepslate".into()};generator.validate("example").unwrap();let dimension=JavaDimensionDefinition{id:"example:pocket".into(),min_y:0,height:256,logical_height:256,sea_level:64,coordinate_scale:1.0,has_skylight:true,has_ceiling:false,ambient_light:0.0,biome_source:BiomeSourceDefinition::Fixed{biome:"minecraft:plains".into()},generator:"example:terrain".into()};dimension.validate("example").unwrap();let ore=JavaOreDefinition{id:"example:tin".into(),block:"example:tin_ore".into(),replaces:"minecraft:stone".into(),vein_size:8,attempts_per_chunk:6,min_y:-32,max_y:64,distribution:OreDistribution::Triangular};ore.validate("example").unwrap();}
 #[test]fn ore_and_structure_candidates_are_deterministic(){let o=JavaOreDefinition{id:"example:tin".into(),block:"example:tin_ore".into(),replaces:"example:stone".into(),vein_size:8,attempts_per_chunk:6,min_y:-32,max_y:64,distribution:OreDistribution::Triangular};o.validate("example").unwrap();let p=o.placements(-2,3,123);assert_eq!(p.len(),6);assert_eq!(p,o.placements(-2,3,123));assert!(p.iter().all(|v|(-32..64).contains(&v.y)));let s=JavaStructureDefinition{id:"example:ruin".into(),biome:"example:ashen".into(),spacing:32,separation:8,salt:1234,min_y:-64,max_y:320};s.validate("example").unwrap();assert_eq!(s.region_candidate(2,-3,99),s.region_candidate(2,-3,99));}
}
