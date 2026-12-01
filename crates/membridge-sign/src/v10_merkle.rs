//! V10 public Triple/Merkle commitment for already-canonical N-Triples terms.
//!
//! This covers the simple public-quad path: sort and deduplicate
//! `keccak256(ntriple)` leaves, pair-hash with odd-duplication, then bind the
//! public root to the no-private-data sentinel. It does not implement RDFC-1.0
//! blank-node canonicalization or private sub-roots.

use std::collections::HashMap;
use std::io::Cursor;

use oxrdf::Dataset;
use oxttl::NQuadsParser;
use serde::Deserialize;
use thiserror::Error;
use tiny_keccak::{Hasher, Keccak};

#[derive(Debug, Error)]
pub enum MerkleError {
    #[error("quad JSON is invalid: {0}")]
    Json(#[from] serde_json::Error),

    #[error("at least one quad is required")]
    Empty,

    #[error("RDF blank-node canonicalization failed: {0}")]
    Rdf(String),
}

#[derive(Debug, Clone, Deserialize)]
pub struct Quad {
    pub subject: String,
    pub predicate: String,
    pub object: String,
}

#[derive(Debug, Clone)]
pub struct MerkleCommitment {
    pub root: String,
    pub leaf_count: usize,
    pub private_data_hash: String,
}

/// Compute the structured V10 public commitment for canonical quads.
pub fn commit(quads: &[Quad]) -> Result<MerkleCommitment, MerkleError> {
    commit_with_private(quads, &[])
}

/// Compute the structured commitment with optional private sub-roots.
pub fn commit_with_private(
    quads: &[Quad],
    private_roots: &[[u8; 32]],
) -> Result<MerkleCommitment, MerkleError> {
    if quads.is_empty() {
        return Err(MerkleError::Empty);
    }
    let canonical_quads = canonicalize_blank_nodes(quads)?;
    let public_leaves: Vec<[u8; 32]> = canonical_quads.iter().map(leaf).collect();
    let (public_root, leaf_count) = tree_root(public_leaves);
    let private_data_hash = if private_roots.is_empty() {
        keccak(b"DKG_NO_PRIVATE_DATA_V10")
    } else {
        tree_root(private_roots.to_vec()).0
    };
    let root = hash_pair(&public_root, &private_data_hash);
    Ok(MerkleCommitment {
        root: format!("0x{}", hex::encode(root)),
        leaf_count,
        private_data_hash: format!("0x{}", hex::encode(private_data_hash)),
    })
}

/// Compute the structured commitment from public and private quads.
///
/// Public blank nodes are canonicalized first; private-only blank nodes are
/// canonicalized after shared nodes are grounded to the public skolem IRIs.
pub fn commit_with_private_quads(
    public_quads: &[Quad],
    private_quads: &[Quad],
) -> Result<MerkleCommitment, MerkleError> {
    if public_quads.is_empty() {
        return Err(MerkleError::Empty);
    }
    let public_map = canonical_blank_map(public_quads)?
        .into_iter()
        .map(|(label, canonical)| (label, format!("urn:dkg:ka-skolem:{canonical}")))
        .collect::<HashMap<_, _>>();
    let public = apply_map(public_quads, &public_map);

    let mut private_map = public_map.clone();
    let grounded = apply_map(private_quads, &public_map);
    let private_only = canonical_blank_map(&grounded)?
        .into_iter()
        .map(|(label, canonical)| (label, format!("urn:dkg:ka-skolem:private:{canonical}")))
        .collect::<HashMap<_, _>>();
    private_map.extend(private_only);
    let private = apply_map(private_quads, &private_map);

    let public_leaves: Vec<[u8; 32]> = public.iter().map(leaf).collect();
    let (public_root, leaf_count) = tree_root(public_leaves);
    let private_data_hash = if private.is_empty() {
        keccak(b"DKG_NO_PRIVATE_DATA_V10")
    } else {
        tree_root(private.iter().map(leaf).collect()).0
    };
    let root = hash_pair(&public_root, &private_data_hash);
    Ok(MerkleCommitment {
        root: format!("0x{}", hex::encode(root)),
        leaf_count,
        private_data_hash: format!("0x{}", hex::encode(private_data_hash)),
    })
}

fn tree_root(mut leaves: Vec<[u8; 32]>) -> ([u8; 32], usize) {
    leaves.sort();
    leaves.dedup();
    let leaf_count = leaves.len();
    if leaf_count == 0 {
        return ([0_u8; 32], 0);
    }
    while leaves.len() > 1 {
        if leaves.len() % 2 == 1 {
            let last = *leaves.last().expect("non-empty layer");
            leaves.push(last);
        }
        let mut next = Vec::with_capacity(leaves.len() / 2);
        let (pairs, _) = leaves.as_chunks::<2>();
        for pair in pairs {
            next.push(hash_pair(&pair[0], &pair[1]));
        }
        leaves = next;
    }
    (leaves[0], leaf_count)
}

fn canonicalize_blank_nodes(quads: &[Quad]) -> Result<Vec<Quad>, MerkleError> {
    let mapping = canonical_blank_map(quads)?
        .into_iter()
        .map(|(label, canonical)| (label, format!("urn:dkg:ka-skolem:{canonical}")))
        .collect::<HashMap<_, _>>();
    Ok(apply_map(quads, &mapping))
}

fn canonical_blank_map(quads: &[Quad]) -> Result<HashMap<String, String>, MerkleError> {
    let has_blank = quads.iter().any(|quad| {
        quad.subject.starts_with("_:")
            || quad.object.starts_with("_:")
            || quad.predicate.starts_with("_:")
    });
    if !has_blank {
        return Ok(HashMap::new());
    }

    let nquads = quads
        .iter()
        .map(|quad| {
            format!(
                "{} {} {} .\n",
                format_term(&quad.subject),
                format_term(&quad.predicate),
                format_term(&quad.object)
            )
        })
        .collect::<String>();
    let parsed = NQuadsParser::new().for_reader(Cursor::new(nquads.into_bytes()));
    let dataset = Dataset::from_iter(
        parsed
            .map(|quad| quad.map_err(|error| MerkleError::Rdf(error.to_string())))
            .collect::<Result<Vec<_>, _>>()?,
    );
    let mapping: HashMap<String, String> =
        rdf_canon::issue(&dataset).map_err(|error| MerkleError::Rdf(error.to_string()))?;
    Ok(mapping
        .into_iter()
        .map(|(label, canonical)| {
            (
                label.trim_start_matches("_:").to_owned(),
                canonical.trim_start_matches("_:").to_owned(),
            )
        })
        .collect())
}

fn apply_map(quads: &[Quad], mapping: &HashMap<String, String>) -> Vec<Quad> {
    let replace = |term: &str| -> String {
        if !term.starts_with("_:") {
            return term.to_owned();
        }
        mapping
            .get(&term[2..])
            .cloned()
            .unwrap_or_else(|| term.to_owned())
    };
    quads
        .iter()
        .map(|quad| Quad {
            subject: replace(&quad.subject),
            predicate: replace(&quad.predicate),
            object: replace(&quad.object),
        })
        .collect()
}

fn leaf(quad: &Quad) -> [u8; 32] {
    let line = format!(
        "{} {} {} .",
        format_term(&quad.subject),
        format_term(&quad.predicate),
        format_term(&quad.object)
    );
    keccak(line.as_bytes())
}

fn format_term(term: &str) -> String {
    if term.starts_with('"') || term.starts_with("_:") || term.starts_with('<') {
        term.to_owned()
    } else {
        format!("<{term}>")
    }
}

fn hash_pair(left: &[u8; 32], right: &[u8; 32]) -> [u8; 32] {
    let mut combined = [0_u8; 64];
    combined[..32].copy_from_slice(left);
    combined[32..].copy_from_slice(right);
    keccak(&combined)
}

fn keccak(bytes: &[u8]) -> [u8; 32] {
    let mut hasher = Keccak::v256();
    let mut output = [0_u8; 32];
    hasher.update(bytes);
    hasher.finalize(&mut output);
    output
}

#[cfg(test)]
mod tests {
    use super::{Quad, commit};

    fn quads() -> Vec<Quad> {
        vec![
            Quad {
                subject: "urn:membridge:test".to_owned(),
                predicate: "https://schema.org/name".to_owned(),
                object: "\"hello\"".to_owned(),
            },
            Quad {
                subject: "urn:membridge:test".to_owned(),
                predicate: "https://schema.org/description".to_owned(),
                object: "\"world\"".to_owned(),
            },
            Quad {
                subject: "urn:membridge:test".to_owned(),
                predicate: "https://schema.org/identifier".to_owned(),
                object: "\"42\"".to_owned(),
            },
        ]
    }

    #[test]
    fn matches_v10_three_leaf_vector() {
        let commitment = commit(&quads()).unwrap();
        assert_eq!(
            commitment.root,
            "0x9b659c2606cf9415d71c03131d2eb8f327ac8b154a3f1f5f88fec2dcf42c359a"
        );
        assert_eq!(commitment.leaf_count, 3);
    }

    #[test]
    fn matches_v10_single_leaf_vector() {
        let commitment = commit(&quads()[..1]).unwrap();
        assert_eq!(
            commitment.root,
            "0x6f54ce3ec03bf43a0813c690e093ed06215b94d61888590480b7b40acc44572b"
        );
        assert_eq!(commitment.leaf_count, 1);
    }

    #[test]
    fn canonicalizes_blank_nodes_like_v10() {
        let quads = vec![
            Quad {
                subject: "_:a".to_owned(),
                predicate: "https://schema.org/name".to_owned(),
                object: "\"blank node\"".to_owned(),
            },
            Quad {
                subject: "_:a".to_owned(),
                predicate: "https://schema.org/knows".to_owned(),
                object: "_:b".to_owned(),
            },
            Quad {
                subject: "_:b".to_owned(),
                predicate: "https://schema.org/name".to_owned(),
                object: "\"other node\"".to_owned(),
            },
        ];
        let commitment = commit(&quads).unwrap();
        assert_eq!(
            commitment.root,
            "0x262fc87daa06de81b28f49940e67d1f9b901e35abff8b0c5e55bb0a35d53c823"
        );
        assert_eq!(commitment.leaf_count, 3);
    }

    #[test]
    fn commits_private_quads_with_the_structured_root() {
        let public = vec![Quad {
            subject: "urn:membridge:test".to_owned(),
            predicate: "https://schema.org/name".to_owned(),
            object: "\"public\"".to_owned(),
        }];
        let private = vec![Quad {
            subject: "urn:membridge:test".to_owned(),
            predicate: "https://schema.org/secret".to_owned(),
            object: "\"private\"".to_owned(),
        }];
        let commitment = super::commit_with_private_quads(&public, &private).unwrap();
        assert_eq!(
            commitment.private_data_hash,
            "0x66e6021a6cee8b6447a7564988b4e1fcdea8a12312e721e9d94fbb738b08238e"
        );
        assert_eq!(
            commitment.root,
            "0x95f3e09f123c522dafdae87af66f8bc1be63649fd4917d3aa2e52e9578ef7ecd"
        );
    }

    #[test]
    fn matches_v10_private_root_vectors() {
        let one = [0x11_u8; 32];
        let commitment = super::commit_with_private(&quads()[..1], &[one]).unwrap();
        assert_eq!(
            commitment.private_data_hash,
            "0x1111111111111111111111111111111111111111111111111111111111111111"
        );
        assert_eq!(
            commitment.root,
            "0xe5a62e75c04b4c773b075df9063480c918db6221079b9c8e87361e382a13a19f"
        );

        let two = [0x22_u8; 32];
        let commitment = super::commit_with_private(&quads()[..1], &[one, two]).unwrap();
        assert_eq!(
            commitment.private_data_hash,
            "0x3e92e0db88d6afea9edc4eedf62fffa4d92bcdfc310dccbe943747fe8302e871"
        );
        assert_eq!(
            commitment.root,
            "0x7c03e62ea096730b60a0f971d9d7da6b9c521bc98899698893b4c7a657f397db"
        );
    }

    #[test]
    fn deduplicates_identical_leaves() {
        let one = quads()[..1].to_vec();
        let duplicate = vec![one[0].clone(), one[0].clone()];
        assert_eq!(commit(&one).unwrap().root, commit(&duplicate).unwrap().root);
    }
}
