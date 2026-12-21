use suntools_plugin::{PluginManifest, ToolProvider};

pub struct JsonToolProvider {
    manifest: PluginManifest,
}

impl Default for JsonToolProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl JsonToolProvider {
    pub fn new() -> Self {
        Self {
            manifest: PluginManifest::builtin(
                "builtin.json",
                "braces",
                suntools_plugin::builtin::features("builtin.json"),
            ),
        }
    }
}

impl ToolProvider for JsonToolProvider {
    fn manifest(&self) -> &PluginManifest {
        &self.manifest
    }
}
