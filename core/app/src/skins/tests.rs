use crate::testing::{Reply, Request, Server};

pub(super) fn png(red: u8) -> Vec<u8> {
    crate::media::tests::png(64, 64, &[red, 20, 30, 255].repeat(64 * 64))
}

#[tokio::test]
async fn texture_cache_keeps_exact_url_and_image_kind_identity() {
    use super::{delivery::TextureDelivery, lookup::ProfileLookup};
    let first = png(11);
    let second = png(22);
    let server = Server::start(vec![Reply::ok(first.clone()), Reply::ok(second.clone())]);
    let delivery = TextureDelivery::new(ProfileLookup::fixture(&server.origin));
    let first_url = server.url("/texture/first");
    let second_url = server.url("/texture/second");
    assert_eq!(
        delivery.skin(&first_url).await.unwrap(),
        crate::media::normalize_skin_png(&first).unwrap().png_bytes
    );
    assert_eq!(
        delivery.skin(&second_url).await.unwrap(),
        crate::media::normalize_skin_png(&second).unwrap().png_bytes
    );
    assert_eq!(
        delivery.skin(&first_url).await.unwrap(),
        crate::media::normalize_skin_png(&first).unwrap().png_bytes
    );
    let requests = server.finish().requests;
    let paths: Vec<_> = requests.iter().map(Request::path).collect();
    assert_eq!(paths, ["/texture/first", "/texture/second"]);
    // Skins and capes are cached apart, so a skin is never returned as a cape.
    assert!(delivery.cape(&first_url).await.is_err());
}

#[tokio::test]
async fn lookup_binds_session_uuid_and_rejects_external_texture_authority() {
    use super::lookup::{ProfileLookup, ProfileMediaError};
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    let profile_id = "12345678123442348234123456789abc";
    let property = STANDARD.encode(
        serde_json::to_vec(&serde_json::json!({"profileId": profile_id,
        "textures":{"SKIN":{"url":"http://127.0.0.1:1/private"}}}))
        .unwrap(),
    );
    let server = Server::start(vec![
        Reply::json(serde_json::json!({"id":profile_id,"name":"PlayerOne"})),
        Reply::json(
            serde_json::json!({"id":profile_id,"properties":[{"name":"textures","value":property}]}),
        ),
    ]);
    assert_eq!(
        ProfileLookup::fixture(&server.origin)
            .lookup("PlayerOne")
            .await
            .unwrap_err(),
        ProfileMediaError::InvalidTexture
    );
    server.finish();
}
