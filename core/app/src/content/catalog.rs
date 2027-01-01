use super::model::*;
use super::provenance::valid_sha512;
use super::provider::*;
use crate::tasks::CancellationToken;
use axial_minecraft::fetch::{self, FetchError, Want};
use serde::de::DeserializeOwned;
use serde_json::value::RawValue;
use std::collections::{HashMap, HashSet};

const DEFAULT_BASE_URL: &str = "https://api.modrinth.com/v2/";
/// Projects, versions or hashes one provider request may name.
pub(super) const MAX_BULK_IDS: usize = 100;

#[derive(Debug, thiserror::Error)]
pub enum ContentError {
    #[error("content metadata could not be decoded: {0}")]
    Parse(#[from] serde_json::Error),
    #[error("content provider request failed: {0}")]
    Provider(#[from] FetchError),
    #[error("content provider request was cancelled")]
    Cancelled,
    #[error("content provider metadata was not valid: {0}")]
    ProviderMetadataInvalid(String),
    #[error("content request was invalid: {0}")]
    Invalid(String),
}

impl ContentError {
    pub fn is_not_found(&self) -> bool {
        matches!(self, Self::Provider(error) if error.status() == Some(404))
    }

    /// Whether the same question can get an answer another time.
    pub fn is_transient(&self) -> bool {
        matches!(self, Self::Provider(error) if error.is_transient())
    }
}

pub type ContentResult<T> = Result<T, ContentError>;

#[derive(Clone)]
pub struct ContentService {
    base_url: reqwest::Url,
    cancellation: CancellationToken,
}

impl Default for ContentService {
    fn default() -> Self {
        Self::at(DEFAULT_BASE_URL)
    }
}

impl ContentService {
    /// The address ends with a slash. Tests answer from this machine.
    pub fn at(base_url: &str) -> Self {
        Self {
            base_url: reqwest::Url::parse(base_url).expect("the address of the content service"),
            cancellation: CancellationToken::new(),
        }
    }

    pub fn with_cancellation(&self, cancellation: CancellationToken) -> Self {
        Self {
            cancellation,
            ..self.clone()
        }
    }

    pub(super) fn cancellation(&self) -> &CancellationToken {
        &self.cancellation
    }

    fn endpoint(&self, path: &str, query: &[(&str, String)]) -> ContentResult<String> {
        let mut url = self
            .base_url
            .join(path)
            .map_err(|_| ContentError::Invalid("invalid content provider endpoint".into()))?;
        if !query.is_empty() {
            url.query_pairs_mut()
                .extend_pairs(query.iter().map(|(key, value)| (*key, value.as_str())));
        }
        Ok(url.to_string())
    }

    async fn read<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, String)],
        body: Option<serde_json::Value>,
        max_bytes: usize,
    ) -> ContentResult<T> {
        let want = Want::new(self.endpoint(path, query)?, max_bytes as u64);
        let answer = async {
            match &body {
                Some(body) => fetch::post(&want, body).await,
                None => fetch::get(&want).await,
            }
        };
        let bytes = self
            .cancellation
            .run(answer)
            .await
            .ok_or(ContentError::Cancelled)??;
        serde_json::from_slice(&bytes).map_err(|_| {
            ContentError::ProviderMetadataInvalid("content provider returned malformed JSON".into())
        })
    }

    pub async fn search(&self, query: &ContentQuery) -> ContentResult<Page<CanonicalContent>> {
        validate_query(query)?;
        let mut params = vec![
            ("index", sort_index(query.sort).to_string()),
            ("offset", query.offset.to_string()),
            ("limit", query.limit.clamp(1, 100).to_string()),
            ("facets", build_facets(query)),
        ];
        if let Some(search) = query
            .search
            .as_ref()
            .filter(|value| !value.trim().is_empty())
        {
            params.push(("query", search.clone()));
        }
        let response = self
            .read("search", &params, None, MAX_PROVIDER_METADATA_BYTES)
            .await?;
        map_search_page(query, response)
    }

    pub async fn detail(&self, id: &CanonicalId) -> ContentResult<ContentDetail> {
        let project = project_id_of(id)?;
        let path = format!("project/{project}");
        let (metadata, versions) = tokio::try_join!(
            self.read(&path, &[], None, MAX_PROVIDER_DETAIL_BYTES),
            self.version_list(&project, vec![]),
        )?;
        map_project_detail(&project, metadata, versions)
    }

    async fn version_list(
        &self,
        project: &str,
        mut params: Vec<(&str, String)>,
    ) -> ContentResult<Vec<Box<RawValue>>> {
        params.push(("include_changelog", "false".into()));
        let path = format!("project/{project}/version");
        self.read(&path, &params, None, MAX_VERSION_LIST_BYTES)
            .await
    }

    pub async fn versions(
        &self,
        id: &CanonicalId,
        filter: &LoaderGameFilter,
    ) -> ContentResult<Vec<ContentVersion>> {
        let project = project_id_of(id)?;
        validate_filter(filter)?;
        let mut params = Vec::new();
        for (name, value) in [
            ("loaders", &filter.loader),
            ("game_versions", &filter.game_version),
        ] {
            if let Some(value) = value.as_ref().filter(|value| !value.is_empty()) {
                params.push((name, json_string_array(std::slice::from_ref(value))));
            }
        }
        let versions = self.version_list(&project, params).await?;
        let versions = map_project_versions(&project, versions)?;
        Ok(versions
            .into_iter()
            .filter(|version| filter.matches(version))
            .collect())
    }

    /// Asked for without compatibility filters. The resolver checks the version
    /// against its project and target.
    pub async fn version(&self, version_id: &str) -> ContentResult<(CanonicalId, ContentVersion)> {
        validate_unique_inputs(
            "version",
            &[version_id.to_string()],
            valid_provider_identity,
        )?;
        let version: dto::Version = self
            .read(
                &format!("version/{version_id}"),
                &[],
                None,
                MAX_PROVIDER_METADATA_BYTES,
            )
            .await?;
        if version.id != version_id {
            return Err(ContentError::ProviderMetadataInvalid(
                "content provider returned a different version".into(),
            ));
        }
        let project = CanonicalId::for_project(ProviderId::Modrinth, &version.project_id);
        Ok((project, map_version(version)?))
    }

    pub async fn metadata(
        &self,
        ids: &[CanonicalId],
    ) -> ContentResult<HashMap<CanonicalId, ProjectMetadata>> {
        let projects = ids
            .iter()
            .map(project_id_of)
            .collect::<ContentResult<Vec<_>>>()?;
        validate_unique_inputs("project", &projects, valid_provider_identity)?;
        let mut result = HashMap::new();
        let mut seen = HashSet::new();
        for chunk in projects.chunks(MAX_BULK_IDS) {
            let requested = chunk.iter().map(String::as_str).collect::<HashSet<_>>();
            let projects: Vec<dto::Project> = self
                .read(
                    "projects",
                    &[("ids", json_string_array(chunk))],
                    None,
                    MAX_PROVIDER_METADATA_BYTES,
                )
                .await?;
            for project in projects {
                validate_batch_result_identity("project", &project.id, &requested, &mut seen)?;
                let kind = kind_from_project_type(&project.project_type).ok_or_else(|| {
                    ContentError::ProviderMetadataInvalid("unknown content project type".into())
                })?;
                result.insert(
                    CanonicalId::for_project(ProviderId::Modrinth, &project.id),
                    ProjectMetadata {
                        kind,
                        title: project.title,
                        icon_url: project.icon_url.filter(|url| !url.is_empty()),
                    },
                );
            }
        }
        Ok(result)
    }

    /// What these files are, by their SHA-512. A version that can't be read is left out.
    pub async fn identify(
        &self,
        hashes: &[String],
    ) -> ContentResult<HashMap<String, VersionIdentity>> {
        validate_unique_inputs("hash", hashes, valid_sha512)?;
        let mut result = HashMap::new();
        let mut seen = HashSet::new();
        for chunk in hashes.chunks(MAX_BULK_IDS) {
            let requested = chunk.iter().map(String::as_str).collect::<HashSet<_>>();
            let body = serde_json::json!({"hashes": chunk, "algorithm": "sha512"});
            let versions: HashMap<String, Box<RawValue>> = self
                .read(
                    "version_files",
                    &[],
                    Some(body),
                    MAX_PROVIDER_METADATA_BYTES,
                )
                .await?;
            for (hash, version) in versions {
                validate_batch_result_identity("hash", &hash, &requested, &mut seen)?;
                let Ok(version) = serde_json::from_str::<dto::Version>(version.get()) else {
                    continue;
                };
                let mut files = version.files.iter();
                let file = files.find(|file| file.hashes.sha512.as_ref() == Some(&hash));
                let size = file.map(|file| file.size).ok_or_else(|| {
                    ContentError::ProviderMetadataInvalid(
                        "content hash identity has no matching published file".into(),
                    )
                })?;
                if let Ok(identity) = map_identity(version) {
                    result.insert(hash, VersionIdentity { size, ..identity });
                }
            }
        }
        Ok(result)
    }

    /// The project and version of each of these files, by its SHA-512. With `newest`, the newest
    /// version of that project that fits the filter and has one of the channels. What can't be
    /// read is left out. At most [`MAX_BULK_IDS`] files.
    pub async fn versions_of_files(
        &self,
        hashes: &[&str],
        newest: Option<(&LoaderGameFilter, &[ReleaseChannel])>,
    ) -> ContentResult<HashMap<String, (CanonicalId, ContentVersion)>> {
        let mut path = "version_files";
        let mut body = serde_json::json!({"hashes": hashes, "algorithm": "sha512"});
        if let Some((filter, channels)) = newest {
            validate_filter(filter)?;
            path = "version_files/update";
            // An empty list would match nothing.
            body["loaders"] = serde_json::json!(filter.loader.as_ref().map(|it| [it]));
            body["game_versions"] = serde_json::json!(filter.game_version.as_ref().map(|it| [it]));
            body["version_types"] = serde_json::json!(channels);
        }
        let versions: HashMap<String, Box<RawValue>> = self
            .read(path, &[], Some(body), MAX_VERSION_LIST_BYTES)
            .await?;
        let read = |version: &RawValue| -> ContentResult<_> {
            let version: dto::Version = serde_json::from_str(version.get())?;
            let project = CanonicalId::for_project(ProviderId::Modrinth, &version.project_id);
            Ok((project, map_version(version)?))
        };
        let versions = versions.into_iter();
        Ok(versions
            .filter_map(|(hash, version)| Some((hash, read(&version).ok()?)))
            .collect())
    }

    pub async fn version_identities(
        &self,
        ids: &[String],
    ) -> ContentResult<HashMap<String, VersionIdentity>> {
        validate_unique_inputs("version", ids, valid_provider_identity)?;
        let mut result = HashMap::new();
        let mut seen = HashSet::new();
        for chunk in ids.chunks(MAX_BULK_IDS) {
            let requested = chunk.iter().map(String::as_str).collect::<HashSet<_>>();
            let versions: Vec<dto::Version> = self
                .read(
                    "versions",
                    &[("ids", json_string_array(chunk))],
                    None,
                    MAX_PROVIDER_METADATA_BYTES,
                )
                .await?;
            for version in versions {
                validate_batch_result_identity("version", &version.id, &requested, &mut seen)?;
                result.insert(version.id.clone(), map_identity(version)?);
            }
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{Reply, Request, Server};
    use serde_json::{Value, json};

    fn fixture(replies: Vec<Reply>) -> (ContentService, Server) {
        let server = Server::start(replies);
        let service = ContentService::at(&server.url("/v2/"));
        (service, server)
    }

    fn published_version(project: &str, id: &str) -> Value {
        json!({"project_id":project,"id":id,"name":"Release","version_number":"1.0",
            "version_type":"release","loaders":["fabric"],"game_versions":["1.21.6"],
            "files":[{"filename":"content.jar","url":"https://cdn.modrinth.com/content.jar",
                "size":42,"primary":true,"hashes":{"sha512":"a".repeat(128)}}],
            "dependencies":[{"version_id":"dependency-pin","dependency_type":"required"}]})
    }

    fn request_url(request: &Request) -> reqwest::Url {
        reqwest::Url::parse(&format!("http://localhost{}", request.path())).unwrap()
    }

    #[tokio::test]
    async fn search_encodes_user_input_and_retains_page_identity() {
        let (service, server) = fixture(vec![Reply::json(json!({
            "hits":[{"project_id":"p1","title":"Sodium","project_type":"mod"}],
            "offset":10,"limit":1,"total_hits":20
        }))]);
        let mut query = ContentQuery::new(ContentKind::Mod);
        query.search = Some("foo & 日本語".into());
        query.offset = 10;
        query.limit = 1;
        query.loader = Some("fabric".into());
        query.game_version = Some("1.21.6".into());
        let page = service.search(&query).await.unwrap();
        assert_eq!(page.items[0].canonical_id.as_str(), "modrinth:p1");
        assert_eq!((page.offset, page.limit, page.total), (10, 1, 20));
        let requests = server.finish().requests;
        let url = request_url(&requests[0]);
        assert_eq!(url.path(), "/v2/search");
        let params = url.query_pairs().collect::<HashMap<_, _>>();
        assert_eq!(params["query"], "foo & 日本語");
        assert_eq!(
            serde_json::from_str::<Value>(&params["facets"]).unwrap(),
            json!([
                ["project_type:mod"],
                ["categories:fabric"],
                ["versions:1.21.6"]
            ])
        );
    }

    #[tokio::test]
    async fn detail_versions_and_exact_pin_use_the_real_provider_boundary() {
        let version = published_version("p1", "v1");
        let mut wrong_loader = published_version("p1", "v2");
        wrong_loader["loaders"] = json!(["forge"]);
        let (service, server) = fixture(vec![
            Reply::json(
                json!({"id":"p1","title":"Project","project_type":"mod","body":"Description",
                "gallery":[{"url":"https://cdn.modrinth.com/gallery.png","title":"Scene"}]}),
            ),
            Reply::json(json!([version.clone()])),
            Reply::json(json!([version.clone(), wrong_loader])),
            Reply::json(version),
        ]);
        let id = CanonicalId("modrinth:p1".into());
        let detail = service.detail(&id).await.unwrap();
        assert_eq!(detail.body, "Description");
        assert_eq!(detail.gallery[0].title.as_deref(), Some("Scene"));
        assert_eq!(
            detail.versions[0].primary_file().unwrap().filename,
            "content.jar"
        );
        let filtered = service
            .versions(
                &id,
                &LoaderGameFilter {
                    loader: Some("fabric".into()),
                    game_version: Some("1.21.6".into()),
                },
            )
            .await
            .unwrap();
        assert_eq!(
            filtered
                .iter()
                .map(|version| version.id.as_str())
                .collect::<Vec<_>>(),
            ["v1"]
        );
        let (actual_project, pinned) = service.version("v1").await.unwrap();
        assert_eq!(actual_project, id);
        assert_eq!(
            pinned.dependencies[0].version_id.as_deref(),
            Some("dependency-pin")
        );
        let requests = server.finish().requests;
        let versions_url = request_url(&requests[2]);
        let params = versions_url.query_pairs().collect::<HashMap<_, _>>();
        assert_eq!(params["loaders"], "[\"fabric\"]");
        assert_eq!(params["game_versions"], "[\"1.21.6\"]");
        assert_eq!(request_url(&requests[3]).path(), "/v2/version/v1");
    }

    fn sodium_plus_versions() -> Value {
        json!([{
            "project_id":"ch7UHY2J","id":"7rxdscKW","name":"2.3.2-alpha.6",
            "version_number":"2.3.2-alpha.6","version_type":"alpha",
            "loaders":["fabric"],"game_versions":["1.21.8"],
            "files":[{
                "filename":"Sodium Plus 2.3.2-alpha.6.mrpack",
                "url":"https://cdn.modrinth.com/data/ch7UHY2J/versions/7rxdscKW/Sodium%20Plus%202.3.2-alpha.6.mrpack",
                "size":224972,"primary":true,
                "hashes":{"sha512":"276570edfc139ab80732c5f90d95a095c60d79508555035d3afc6cc66319d09c9756cd2377ed2e2b49e1f0e56c169c86292677b7e77f230c9b6532768b8cfec2"}
            }],
            "dependencies":[
                {"project_id":"AANobbMI","version_id":"ND4ROcMQ",
                    "file_name":null,"dependency_type":"embedded"},
                {"project_id":null,"version_id":null,
                    "file_name":"CatEyes-v7_Fabric-1.21.1.jar","dependency_type":"embedded"}
            ]
        }, {
            "project_id":"ch7UHY2J","id":"DU3jnX8R","name":"v2.0.0_beta8+1.19.3",
            "version_number":"2.0.0-beta8","version_type":"beta",
            "loaders":["fabric"],"game_versions":["1.19.3"],
            "files":[{
                "filename":"Sodium Plus-2.0.0-beta8.mrpack",
                "url":"https://cdn.modrinth.com/data/ch7UHY2J/versions/DU3jnX8R/Sodium%20Plus-2.0.0-beta8.mrpack",
                "size":3355675,"primary":true,
                "hashes":{"sha512":"c68163c60b65e05fff4d6bbeb2a81724bb1cfe5daf82090babfae3a6c482a477e40c5815805b74f47c340b3d7aa833c106b6370e2a024dd650bec30a42b9645e"}
            }],
            "dependencies":[{"project_id":null,"version_id":null,
                "file_name":null,"dependency_type":"embedded"}]
        }, {
            "project_id":"ch7UHY2J","id":"DdnfdzjY","name":"Version 1.2.0",
            "version_number":"1.2.0","version_type":"beta",
            "loaders":["fabric"],"game_versions":["1.19"],
            "files":[{
                "filename":"Sodium_Plus-1.2.0_1.19.mrpack",
                "url":"https://cdn.modrinth.com/data/ch7UHY2J/versions/1.2.0/Sodium_Plus-1.2.0_1.19.mrpack",
                "size":2641977,"primary":true,
                "hashes":{"sha512":"cb1664e44473d3547d34629d774f263f12348f2373ef51315f4e85d209b1122d8334027a2a225d8b6035a7054c973093ef1ad9fdf570a4ae71779c5728f6abb2"}
            }],
            "dependencies":[{"project_id":null,"version_id":null,
                "file_name":"held-item-info-1.3.0.jar","dependency_type":"required"}]
        }])
    }

    #[tokio::test]
    async fn pack_versions_accept_embedded_file_labels_but_refuse_unidentified_required_files() {
        use super::super::packs::{PackError, PackVersion, resolve_pack_version};

        let project = json!({"id":"ch7UHY2J","title":"Sodium Plus","project_type":"modpack"});
        let versions = sodium_plus_versions();
        let (service, server) = fixture(vec![
            Reply::json(project.clone()),
            Reply::json(versions.clone()),
            Reply::json(versions.clone()),
            Reply::json(json!([project])),
            Reply::json(versions[0].clone()),
            Reply::json(json!([project])),
            Reply::json(versions[2].clone()),
        ]);
        let id = CanonicalId("modrinth:ch7UHY2J".into());
        let detail = service.detail(&id).await.unwrap();
        assert_eq!(detail.content.kind, ContentKind::Modpack);
        let version = &detail.versions[0];
        assert_eq!((version.id.as_str(), version.files.len()), ("7rxdscKW", 1));
        assert_eq!(
            version.dependencies,
            [ContentDependency {
                project_id: Some("AANobbMI".into()),
                version_id: Some("ND4ROcMQ".into()),
                kind: DependencyKind::Embedded,
            }]
        );
        assert!(detail.versions[1].dependencies.is_empty());
        assert_eq!(
            serde_json::to_value(&detail.versions[2].dependencies).unwrap(),
            json!([{"kind":"required"}])
        );
        let identities = service
            .version_identities(&["7rxdscKW".into(), "DU3jnX8R".into(), "DdnfdzjY".into()])
            .await
            .unwrap();
        for version in &detail.versions {
            assert_eq!(identities[&version.id].dependencies, version.dependencies);
        }
        let (_, version) = resolve_pack_version(&service, &id, PackVersion::Exact("7rxdscKW"))
            .await
            .unwrap();
        assert_eq!(version.id, "7rxdscKW");
        assert!(matches!(
            resolve_pack_version(&service, &id, PackVersion::Exact("DdnfdzjY")).await,
            Err(PackError::Invalid(
                "required dependency could not be identified"
            ))
        ));
        let paths = server.finish().requests;
        let paths = paths
            .iter()
            .map(|request| request_url(request).path().to_owned());
        assert_eq!(
            paths.collect::<Vec<_>>(),
            [
                "/v2/project/ch7UHY2J",
                "/v2/project/ch7UHY2J/version",
                "/v2/versions",
                "/v2/projects",
                "/v2/version/7rxdscKW",
                "/v2/projects",
                "/v2/version/DdnfdzjY"
            ]
        );
    }

    #[tokio::test]
    async fn provider_hash_lookup_preserves_file_identity_and_version_dependencies() {
        let hash = "a".repeat(128);
        let version = published_version("p1", "v1");
        let (service, server) = fixture(vec![
            Reply::json(json!({&hash: version.clone()})),
            Reply::json(json!([version])),
            Reply::json(json!([{"id":"p1","title":"Project","project_type":"shader"}])),
        ]);
        let identities = service.identify(std::slice::from_ref(&hash)).await.unwrap();
        assert_eq!(identities[&hash].project_id, "p1");
        assert_eq!(identities[&hash].size, Some(42));
        assert_eq!(
            identities[&hash].dependencies[0].version_id.as_deref(),
            Some("dependency-pin")
        );
        assert_eq!(
            service.version_identities(&["v1".into()]).await.unwrap()["v1"].version_id,
            "v1"
        );
        let id = CanonicalId("modrinth:p1".into());
        let metadata = service.metadata(std::slice::from_ref(&id)).await.unwrap();
        assert_eq!(metadata[&id].kind, ContentKind::ShaderPack);
        let requests = server.finish().requests;
        assert!(requests[0].line.starts_with("POST /v2/version_files "));
        let body: Value = serde_json::from_slice(&requests[0].body).unwrap();
        assert_eq!(body, json!({"hashes":[hash],"algorithm":"sha512"}));
    }

    #[tokio::test]
    async fn a_file_whose_version_cannot_be_read_does_not_hide_the_others() {
        let [readable, other] = ["a", "b"].map(|digit| digit.repeat(128));
        let mut unreadable = published_version("p2", "v2");
        unreadable["files"][0]["hashes"]["sha512"] = json!(other);
        unreadable["dependencies"] = json!([{"dependency_type":"required"}]);
        let (service, server) = fixture(vec![Reply::json(
            json!({&readable: published_version("p1", "v1"), &other: unreadable}),
        )]);
        let identities = service.identify(&[readable.clone(), other]).await.unwrap();
        assert_eq!(identities.keys().collect::<Vec<_>>(), [&readable]);
        server.finish();
    }

    #[tokio::test]
    async fn batches_chunk_at_one_hundred_and_do_not_accept_foreign_results() {
        let ids = (0..101)
            .map(|index| CanonicalId(format!("modrinth:p{index}")))
            .collect::<Vec<_>>();
        let (service, server) = fixture(vec![Reply::json(json!([])), Reply::json(json!([]))]);
        assert!(service.metadata(&ids).await.unwrap().is_empty());
        let requests = server.finish().requests;
        assert_eq!(requests.len(), 2);
        for (request, expected_count) in requests.iter().zip([100, 1]) {
            let url = request_url(request);
            let ids = url.query_pairs().find(|(key, _)| key == "ids").unwrap().1;
            assert_eq!(
                serde_json::from_str::<Vec<String>>(&ids).unwrap().len(),
                expected_count
            );
        }
        let (service, server) = fixture(vec![Reply::json(
            json!([{"id":"foreign","title":"Foreign","project_type":"mod"}]),
        )]);
        assert!(matches!(
            service.metadata(&ids[..1]).await,
            Err(ContentError::ProviderMetadataInvalid(_))
        ));
        server.finish();
    }

    #[tokio::test]
    async fn malformed_provider_data_and_http_failures_never_become_empty_success() {
        let (service, server) = fixture(vec![
            Reply::ok("{"),
            Reply::status(429, "sensitive upstream failure"),
            Reply::json(published_version("p1", "different")),
            Reply::json(json!({"b".repeat(128): published_version("p1", "v1")})),
        ]);
        assert!(matches!(
            service.search(&ContentQuery::new(ContentKind::Mod)).await,
            Err(ContentError::ProviderMetadataInvalid(_))
        ));
        let error = service
            .search(&ContentQuery::new(ContentKind::Mod))
            .await
            .unwrap_err();
        assert!(matches!(&error, ContentError::Provider(error) if error.status() == Some(429)));
        assert!(!error.to_string().contains("sensitive"));
        assert!(matches!(
            service.version("v1").await,
            Err(ContentError::ProviderMetadataInvalid(_))
        ));
        // A hash answer must contain the requested file.
        assert!(matches!(
            service.identify(&["b".repeat(128)]).await,
            Err(ContentError::ProviderMetadataInvalid(_))
        ));
        server.finish();
    }

    #[tokio::test]
    async fn invalid_input_and_cancelled_reads_never_issue_provider_requests() {
        let (service, server) = fixture(vec![]);
        let id = CanonicalId("modrinth:../other".into());
        assert!(matches!(
            service.detail(&id).await,
            Err(ContentError::Invalid(_))
        ));
        assert!(matches!(
            service.versions(&id, &LoaderGameFilter::default()).await,
            Err(ContentError::Invalid(_))
        ));
        assert!(matches!(
            service.metadata(&[id]).await,
            Err(ContentError::Invalid(_))
        ));
        assert!(matches!(
            service.identify(&["bad".into()]).await,
            Err(ContentError::Invalid(_))
        ));
        assert!(matches!(
            service
                .version_identities(&["same".into(), "same".into()])
                .await,
            Err(ContentError::Invalid(_))
        ));
        let cancellation = CancellationToken::new();
        cancellation.cancel();
        let cancelled = service.with_cancellation(cancellation);
        assert!(matches!(
            cancelled.version("v1").await,
            Err(ContentError::Cancelled)
        ));
        assert!(server.finish().requests.is_empty());
    }

    #[tokio::test]
    #[ignore = "performs read-only requests against the live Modrinth API"]
    async fn live_modrinth_search_detail_versions_and_hash_identity_roundtrip() {
        let service = ContentService::default();
        let mut query = ContentQuery::new(ContentKind::Mod);
        query.search = Some("sodium".into());
        query.loader = Some("fabric".into());
        query.game_version = Some("1.21.6".into());
        query.limit = 5;
        let page = service.search(&query).await.unwrap();
        assert!(!page.items.is_empty());
        let id = CanonicalId("modrinth:AANobbMI".into());
        let detail = service.detail(&id).await.unwrap();
        assert_eq!(detail.content.canonical_id, id);
        assert_eq!(detail.content.title.to_lowercase(), "sodium");
        let versions = service
            .versions(
                &id,
                &LoaderGameFilter {
                    loader: Some("fabric".into()),
                    game_version: Some("1.21.6".into()),
                },
            )
            .await
            .unwrap();
        let chosen = versions.first().expect("Sodium for Fabric 1.21.6");
        let hash = chosen.primary_file().unwrap().sha512.as_ref().unwrap();
        let identity = service.identify(std::slice::from_ref(hash)).await.unwrap();
        assert_eq!(identity[hash].project_id, "AANobbMI");
        assert_eq!(identity[hash].version_id, chosen.id);
    }
}
