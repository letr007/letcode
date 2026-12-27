use super::*;
use jwt_simple::prelude::{Claims, RS256KeyPair, RSAKeyPairLike};
use serde_json::json;

#[test]
fn id_token_is_bound_to_the_issued_client_and_login_nonce() {
    let signer = RS256KeyPair::generate(2048).unwrap().with_key_id("test");
    let key = signer.public_key().to_components();
    let keys = || KeySet {
        keys: vec![
            json!({"kid":"test","kty":"RSA","n":URL_SAFE_NO_PAD.encode(&key.n),"e":URL_SAFE_NO_PAD.encode(&key.e)}),
        ],
    };
    let token = signer
        .sign(
            Claims::with_custom_claims(
                json!({"email":"user@example.org"}),
                jwt_simple::prelude::Duration::from_secs(120),
            )
            .with_issuer(ISSUER)
            .with_subject("subject")
            .with_audience("client")
            .with_nonce("nonce"),
        )
        .unwrap();
    let identity = verify(&token, "client", "nonce", keys()).unwrap();
    assert_eq!(identity.sub, "subject");
    assert_eq!(identity.email.as_deref(), Some("user@example.org"));
    assert!(verify(&token, "other-client", "nonce", keys()).is_err());
    assert!(verify(&token, "client", "other-nonce", keys()).is_err());
}

#[test]
fn plan_catalog_preserves_visible_slugs_in_account_order() {
    let list = parse_models(json!({"models":[
        {"slug":"new","display_name":"New","visibility":"list"},
        {"slug":"private","visibility":"hide"},
        {"slug":"base","visibility":"list"}
    ]}))
    .unwrap();
    assert_eq!(
        list.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
        ["new", "base"]
    );
    assert_eq!(list[0].display_name.as_deref(), Some("New"));
}
