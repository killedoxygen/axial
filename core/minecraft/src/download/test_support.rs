//! Lets tests install from a server of their own.

#[derive(Clone, Debug)]
pub struct InstallTestEndpoints {
    version_manifest: String,
    runtime_catalog: String,
    asset_objects: String,
    fabric: reqwest::Url,
}

impl InstallTestEndpoints {
    /// All addresses lead to one server on this computer. Only exists with the
    /// feature `test-support`.
    pub fn from_loopback_base_url(base_url: &str) -> Self {
        let url = reqwest::Url::parse(base_url).unwrap();
        assert!(crate::fetch::is_loopback(&url));
        Self {
            version_manifest: url.join("version_manifest_v2.json").unwrap().into(),
            runtime_catalog: url.join("java-runtime/all.json").unwrap().into(),
            asset_objects: url.join("assets/objects").unwrap().into(),
            fabric: url.join("v2/versions/").unwrap(),
        }
    }

    pub(crate) fn version_manifest(&self) -> &str {
        &self.version_manifest
    }

    pub fn runtime_catalog(&self) -> &str {
        &self.runtime_catalog
    }

    pub(crate) fn asset_objects(&self) -> &str {
        &self.asset_objects
    }

    pub fn fabric_builds(&self, minecraft_version: &str) -> reqwest::Url {
        self.fabric_url(&["loader", minecraft_version])
    }

    pub(crate) fn fabric_profile(
        &self,
        minecraft_version: &str,
        loader_version: &str,
    ) -> reqwest::Url {
        self.fabric_url(&[
            "loader",
            minecraft_version,
            loader_version,
            "profile",
            "json",
        ])
    }

    fn fabric_url(&self, segments: &[&str]) -> reqwest::Url {
        let mut url = self.fabric.clone();
        url.path_segments_mut()
            .expect("validated fixture HTTP origin")
            .pop_if_empty()
            .extend(segments.iter().copied());
        url
    }
}
