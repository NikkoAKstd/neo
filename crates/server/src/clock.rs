//! Conversion unique « temps Unix -> secondes fractionnaires » lue par l'app
//! (`turn_started_at`, `started_at`, `last_active`...). Toute valeur de ce
//! genre passe par ici : deux conversions différentes (division, produit,
//! `as_secs_f64`) peuvent différer d'un ulp et casser les égalités entre
//! `session.resume`, `session.info` et le registre.

use std::time::{SystemTime, UNIX_EPOCH};

/// Millisecondes Unix -> secondes fractionnaires.
pub fn ms_to_secs(ms: i64) -> f64 {
    ms as f64 / 1000.0
}

/// Heure courante en secondes fractionnaires, issue des MÊMES millisecondes
/// entières que [`ms_to_secs`] (pas de `as_secs_f64`, qui garde les nanosecondes).
pub fn now_secs_f64() -> f64 {
    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64);
    ms_to_secs(ms)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ms_to_secs_is_exact_division() {
        assert_eq!(ms_to_secs(0), 0.0);
        assert_eq!(ms_to_secs(1500), 1.5);
        assert_eq!(ms_to_secs(1_795_083_959_503), 1_795_083_959.503);
    }

    #[test]
    fn a_value_survives_the_json_round_trip_bit_for_bit() {
        // Cause racine de l'échec intermittent de `reconnect` : sans la
        // fonction `float_roundtrip` de serde_json, la lecture d'un f64 écrit
        // par le serveur pouvait différer d'un ulp.
        let mut ms: i64 = 1_795_083_959_000;
        for i in 0..20_000 {
            ms += 1 + (i % 7);
            // Valeur à la milliseconde ET valeur à la nanoseconde
            // (`Duration::as_secs_f64`, ancienne source de `started_at`).
            let ns = (i as u64).wrapping_mul(2_654_435_761) % 1_000_000_000;
            let v = if i % 2 == 0 {
                ms_to_secs(ms)
            } else {
                (ms / 1000) as f64 + ns as f64 / 1e9
            };
            let text = serde_json::to_string(&v).unwrap();
            let back: f64 = serde_json::from_str(&text).unwrap();
            assert_eq!(back.to_bits(), v.to_bits(), "{text}");
            let via_value = serde_json::from_str::<serde_json::Value>(&text).unwrap();
            assert_eq!(via_value.as_f64().unwrap().to_bits(), v.to_bits(), "{text}");
        }
    }

    #[test]
    fn now_is_a_whole_number_of_milliseconds() {
        let n = now_secs_f64();
        assert!(n > 1.6e9);
        assert_eq!(ms_to_secs((n * 1000.0).round() as i64), n);
    }
}
