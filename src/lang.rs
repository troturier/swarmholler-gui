//! Language normalisation: catalogs mix English names ("french") and ISO
//! codes ("fr", Gutenberg). Both are grouped under one canonical key with a
//! French label.

/// (canonical key, French label, equivalent ISO 639-1 codes)
const LANGS: &[(&str, &str, &[&str])] = &[
    ("english", "Anglais", &["en"]),
    ("french", "Français", &["fr"]),
    ("russian", "Russe", &["ru"]),
    ("german", "Allemand", &["de"]),
    ("spanish", "Espagnol", &["es"]),
    ("italian", "Italien", &["it"]),
    ("chinese", "Chinois", &["zh"]),
    ("portuguese", "Portugais", &["pt"]),
    ("dutch", "Néerlandais", &["nl"]),
    ("ukrainian", "Ukrainien", &["uk"]),
    ("japanese", "Japonais", &["ja"]),
    ("romanian", "Roumain", &["ro"]),
    ("turkish", "Turc", &["tr"]),
    ("polish", "Polonais", &["pl"]),
    ("lithuanian", "Lituanien", &["lt"]),
    ("indonesian", "Indonésien", &["id"]),
    ("bulgarian", "Bulgare", &["bg"]),
    ("greek", "Grec", &["el"]),
    ("hungarian", "Hongrois", &["hu"]),
    ("swedish", "Suédois", &["sv"]),
    ("catalan", "Catalan", &["ca"]),
    ("arabic", "Arabe", &["ar"]),
    ("persian", "Persan", &["fa"]),
    ("finnish", "Finnois", &["fi"]),
    ("kazakh", "Kazakh", &["kk"]),
    ("hindi", "Hindi", &["hi"]),
    ("latin", "Latin", &["la"]),
    ("czech", "Tchèque", &["cs"]),
    ("danish", "Danois", &["da"]),
    ("serbian", "Serbe", &["sr"]),
    ("belarusian", "Biélorusse", &["be"]),
    ("croatian", "Croate", &["hr"]),
    ("urdu", "Ourdou", &["ur"]),
    ("hebrew", "Hébreu", &["he"]),
    ("mongolian", "Mongol", &["mn"]),
    ("norwegian", "Norvégien", &["no", "nb", "nn"]),
    ("korean", "Coréen", &["ko"]),
    ("vietnamese", "Vietnamien", &["vi"]),
    ("esperanto", "Espéranto", &["eo"]),
    ("slovak", "Slovaque", &["sk"]),
    ("slovenian", "Slovène", &["sl"]),
    ("estonian", "Estonien", &["et"]),
    ("latvian", "Letton", &["lv"]),
    ("georgian", "Géorgien", &["ka"]),
    ("armenian", "Arménien", &["hy"]),
    ("azerbaijani", "Azéri", &["az"]),
    ("uzbek", "Ouzbek", &["uz"]),
    ("bengali", "Bengali", &["bn"]),
    ("tamil", "Tamoul", &["ta"]),
    ("thai", "Thaï", &["th"]),
    ("malay", "Malais", &["ms"]),
    ("tagalog", "Tagalog", &["tl"]),
    ("welsh", "Gallois", &["cy"]),
    ("irish", "Irlandais", &["ga"]),
    ("icelandic", "Islandais", &["is"]),
    ("galician", "Galicien", &["gl"]),
    ("basque", "Basque", &["eu"]),
    ("afrikaans", "Afrikaans", &["af"]),
    ("swahili", "Swahili", &["sw"]),
    ("macedonian", "Macédonien", &["mk"]),
    ("albanian", "Albanais", &["sq"]),
    ("bosnian", "Bosnien", &["bs"]),
    ("occitan", "Occitan", &["oc"]),
    ("breton", "Breton", &["br"]),
];

/// Canonical key for a raw catalog value.
pub fn canonical(raw: &str) -> String {
    let lower = raw.trim().to_lowercase();
    if lower.is_empty() {
        return String::new();
    }
    LANGS
        .iter()
        .find(|(name, _, codes)| *name == lower || codes.contains(&lower.as_str()))
        .map(|(name, _, _)| name.to_string())
        .unwrap_or(lower)
}

/// French label for a canonical key or raw value.
pub fn label(raw: &str) -> String {
    let key = canonical(raw);
    match key.as_str() {
        "" => "Non renseignée".into(),
        "other" => "Autre (non précisée)".into(),
        _ => LANGS
            .iter()
            .find(|(name, _, _)| *name == key)
            .map(|(_, fr, _)| fr.to_string())
            .unwrap_or_else(|| {
                // Unknown value: shown as is, capitalised.
                let mut chars = key.chars();
                chars
                    .next()
                    .map(|c| c.to_uppercase().chain(chars).collect())
                    .unwrap_or_default()
            }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_and_names_merge() {
        assert_eq!(canonical("fr"), "french");
        assert_eq!(canonical("French"), "french");
        assert_eq!(label("en"), "Anglais");
        assert_eq!(label(""), "Non renseignée");
        assert_eq!(label("klingon"), "Klingon");
    }
}
