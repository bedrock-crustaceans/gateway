use bedrock::auth::auth_data::{AuthData, AuthPayload, AuthType};
use bedrock::auth::chain::encode_public_key;
use bedrock::auth::connection_request::ConnectionRequest;
use bedrock::network::encryption::Encryption;
use bedrock::network::login::handshake::client_finish_encryption;
use p384::SecretKey;
use p384::elliptic_curve::Generate;

pub struct ProxyKeys {
    secret: SecretKey,
}

impl ProxyKeys {
    pub fn generate() -> Self {
        Self {
            secret: SecretKey::generate_from_rng(&mut rand::rng()),
        }
    }

    pub fn forge_login(&self, request: &[u8]) -> Option<Vec<u8>> {
        ConnectionRequest::parse(request).ok()?.resigned(&self.secret).ok()?.to_bytes().ok()
    }

    pub fn public_key_base64(&self) -> Option<String> {
        encode_public_key(&self.secret.public_key()).ok()
    }

    pub fn forge_online_login(&self, request: &[u8], multiplayer_token: String) -> Option<Vec<u8>> {
        let mut forged = ConnectionRequest::parse(request).ok()?.resigned(&self.secret).ok()?;
        forged.auth = AuthData {
            auth_type: AuthType::Online,
            auth_payload: AuthPayload::Token(multiplayer_token),
        };
        forged.to_bytes().ok()
    }

    pub fn server_encryption(&self, handshake_jwt: &str) -> Option<Encryption> {
        client_finish_encryption(handshake_jwt, &self.secret).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bedrock::auth::chain::ChainRoot;
    use bedrock::auth::client_data::ClientData;
    use bedrock::network::login::handshake::server_begin_encryption;

    fn client_login() -> Vec<u8> {
        let client = SecretKey::generate_from_rng(&mut rand::rng());
        let client_data = ClientData::offline("1.21.0", "127.0.0.1:19132", "Steve");
        ConnectionRequest::self_signed(&client, "Steve", &client_data).unwrap().to_bytes().unwrap()
    }

    #[test]
    fn forged_login_verifies_under_the_proxy_key() {
        let proxy = ProxyKeys::generate();

        let forged = ConnectionRequest::parse(&proxy.forge_login(&client_login()).unwrap()).unwrap();
        let login = forged.verify(None, &ChainRoot::default()).unwrap();

        assert_eq!(login.authentication.identity().display_name, "Steve");
        assert_eq!(login.authentication.identity().public_key().unwrap(), proxy.secret.public_key());
    }

    #[test]
    fn online_login_carries_the_token_and_a_client_data_signed_by_the_proxy_key() {
        let proxy = ProxyKeys::generate();
        let claims = serde_json::json!({
            "mid": "playfab", "xid": "2535400000000001", "xname": "Alex", "cpk": proxy.public_key_base64().unwrap(),
            "exp": 4_000_000_000u64, "nbf": 0,
        });
        let header = bedrock::auth::Header {
            alg: "ES384".into(),
            kid: None,
            x5u: None,
        };
        let token = bedrock::auth::encode_es384(&header, &claims, &proxy.secret).unwrap();

        let forged = ConnectionRequest::parse(&proxy.forge_online_login(&client_login(), token.clone()).unwrap()).unwrap();

        assert_eq!(forged.auth.auth_type, AuthType::Online);
        assert_eq!(forged.auth.auth_payload, AuthPayload::Token(token));
        let identity = forged.auth.unverified_identity().unwrap();
        assert_eq!(identity.xuid, "2535400000000001");
        assert_eq!(identity.public_key().unwrap(), proxy.secret.public_key());
        assert!(identity.verify_client_data::<serde_json::Value>(&forged.client_data).is_ok());
    }

    #[test]
    fn garbage_login_is_not_forged() {
        assert!(ProxyKeys::generate().forge_login(&[1, 2, 3]).is_none());
    }

    #[test]
    fn server_handshake_derives_matching_encryption() {
        let proxy = ProxyKeys::generate();
        let server = SecretKey::generate_from_rng(&mut rand::rng());
        let (token, mut theirs) = server_begin_encryption(&proxy.secret.public_key(), &server, &[7; 16]).unwrap();

        let mut ours = proxy.server_encryption(&token).unwrap();

        let encrypted = ours.encrypt(b"hello").unwrap();
        assert_eq!(theirs.decrypt(encrypted).unwrap(), b"hello");
    }
}
