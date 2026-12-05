//! Read-only validation of the Mixin and access-widener resources declared by installed Fabric mods.
//!
//! This is a preflight stage only: it does not transform classes or claim that Fabric is running.
use crate::{fabric_transform, java_classpath::ModArtifact};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TransformPreflight {
    pub mixin_configs: usize,
    pub mixin_classes: usize,
    pub access_widener_rules: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TransformPreflightError {
    pub mod_id: String,
    pub resource: String,
    pub message: String,
}

impl std::fmt::Display for TransformPreflightError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}: {}", self.mod_id, self.resource, self.message)
    }
}

impl std::error::Error for TransformPreflightError {}

/// Validate every declared Mixin config and access widener without loading mod classes.
pub fn validate_transform_resources(
    profile_root: &std::path::Path,
    artifacts: &[ModArtifact],
) -> Result<TransformPreflight, TransformPreflightError> {
    let mut report = TransformPreflight::default();
    for artifact in artifacts {
        let jar = profile_root.join(&artifact.jar);
        let configs = fabric_transform::read_mixin_configs(&jar, &artifact.metadata.mixins)
            .map_err(|message| TransformPreflightError {
                mod_id: artifact.id.clone(),
                resource: "Mixin configuration".into(),
                message,
            })?;
        for config in &configs {
            report.mixin_classes += config.common.len() + config.client.len() + config.server.len();
        }
        report.mixin_configs += configs.len();

        if let Some(path) = &artifact.metadata.access_widener {
            let access = fabric_transform::read_access_widener(&jar, path)
                .map_err(|message| TransformPreflightError {
                    mod_id: artifact.id.clone(),
                    resource: path.clone(),
                    message,
                })?;
            report.access_widener_rules += access.entries.len();
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_empty_transform_declarations() {
        let root = std::env::temp_dir().join(format!("fabric-preflight-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let artifact = ModArtifact {
            id: "plain".into(),
            version: "1.0.0".into(),
            jar: "plain.jar".into(),
            nested_jars: Vec::new(),
            metadata: crate::fabric::Metadata::parse(
                r#"{"schemaVersion":1,"id":"plain","version":"1.0.0"}"#,
            ).unwrap(),
        };
        let jar = root.join("plain.jar");
        let file = std::fs::File::create(&jar).unwrap();
        zip::ZipWriter::new(file).finish().unwrap();
        let report = validate_transform_resources(&root, &[artifact]).unwrap();
        assert_eq!(report, TransformPreflight::default());
        std::fs::remove_dir_all(root).unwrap();
    }
}
