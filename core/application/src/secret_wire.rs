//! Serde adapters for the few places a secret must cross a process boundary: a password or API
//! key typed in the UI, on its way to the backend that stores it. Use with
//! `#[serde(with = "application::secret_wire::one")]` (or `option`, `map`).
//!
//! Only commands carry secrets, and only towards the backend; nothing the backend sends back
//! contains one. `Debug` stays redacted because the values remain `SecretString`.

use secrecy::{ExposeSecret, SecretString};

/// A single `SecretString`.
pub mod one {
    use super::*;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(value: &SecretString, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(value.expose_secret())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<SecretString, D::Error> {
        Ok(SecretString::from(String::deserialize(d)?))
    }
}

/// An optional `SecretString`.
pub mod option {
    use super::*;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(value: &Option<SecretString>, s: S) -> Result<S::Ok, S::Error> {
        match value {
            Some(v) => s.serialize_some(v.expose_secret()),
            None => s.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<SecretString>, D::Error> {
        Ok(Option::<String>::deserialize(d)?.map(SecretString::from))
    }
}

/// A map of named secrets.
pub mod map {
    use std::collections::BTreeMap;

    use super::*;
    use serde::{Deserialize, Deserializer, Serializer, ser::SerializeMap};

    pub fn serialize<S: Serializer>(
        value: &BTreeMap<String, SecretString>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        let mut map = s.serialize_map(Some(value.len()))?;
        for (k, v) in value {
            map.serialize_entry(k, v.expose_secret())?;
        }
        map.end()
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<BTreeMap<String, SecretString>, D::Error> {
        Ok(BTreeMap::<String, String>::deserialize(d)?
            .into_iter()
            .map(|(k, v)| (k, SecretString::from(v)))
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use serde::{Deserialize, Serialize};

    use super::*;

    #[derive(Serialize, Deserialize)]
    struct Holder {
        #[serde(with = "one")]
        one: SecretString,
        #[serde(with = "option")]
        some: Option<SecretString>,
        #[serde(with = "option")]
        none: Option<SecretString>,
        #[serde(with = "map")]
        named: std::collections::BTreeMap<String, SecretString>,
    }

    #[test]
    fn secrets_round_trip_and_debug_stays_redacted() {
        let holder = Holder {
            one: SecretString::from("pw"),
            some: Some(SecretString::from("k")),
            none: None,
            named: [("a".to_owned(), SecretString::from("s"))].into(),
        };
        let json = serde_json::to_string(&holder).expect("serialize");
        let back: Holder = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back.one.expose_secret(), "pw");
        assert_eq!(back.some.as_ref().map(|s| s.expose_secret()), Some("k"));
        assert!(back.none.is_none());
        assert_eq!(back.named["a"].expose_secret(), "s");
        assert!(!format!("{:?}", back.one).contains("pw"));
    }
}
