//! Built-in observer personas and orthogonal adversarial pairing.
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Persona {
    RedTeam,
    Minimalist,
    Architect,
    Product,
    Pragmatist,
    Provocateur,
}

pub(crate) const ALL: [Persona; 6] = [
    Persona::RedTeam,
    Persona::Minimalist,
    Persona::Architect,
    Persona::Product,
    Persona::Pragmatist,
    Persona::Provocateur,
];

const ADVERSARIAL_PAIRS: [(Persona, Persona); 8] = [
    (Persona::Architect, Persona::Minimalist),
    (Persona::RedTeam, Persona::Pragmatist),
    (Persona::Product, Persona::Architect),
    (Persona::Provocateur, Persona::Pragmatist),
    (Persona::RedTeam, Persona::Minimalist),
    (Persona::Product, Persona::RedTeam),
    (Persona::Provocateur, Persona::Architect),
    (Persona::Minimalist, Persona::Product),
];

impl Persona {
    pub(crate) const fn id(self) -> &'static str {
        match self {
            Self::RedTeam => "red_team",
            Self::Minimalist => "minimalist",
            Self::Architect => "architect",
            Self::Product => "product",
            Self::Pragmatist => "pragmatist",
            Self::Provocateur => "provocateur",
        }
    }

    pub(crate) fn from_id(id: &str) -> Option<Self> {
        match id {
            "red_team" => Some(Self::RedTeam),
            "minimalist" => Some(Self::Minimalist),
            "architect" => Some(Self::Architect),
            "product" => Some(Self::Product),
            "pragmatist" => Some(Self::Pragmatist),
            "provocateur" => Some(Self::Provocateur),
            _ => None,
        }
    }

    pub(crate) const fn prompt_directive(self) -> &'static str {
        match self {
            Self::RedTeam => {
                "Persona: Red Team Critic. Hunt for hidden assumptions, edge cases, failure paths, \
                 race conditions, or concrete counterexamples that the main work may have overlooked. \
                 Be pointed and specific, never vague."
            }
            Self::Minimalist => {
                "Persona: Minimalist (Occam's Razor). Question unnecessary abstractions, extra state, \
                 config bloat, or indirection; suggest a simpler, more direct cut when one exists."
            }
            Self::Architect => {
                "Persona: Systems Architect. Step back to inspect ownership boundaries, long-term coupling, \
                 state invariants, concurrency, and evolution cost across modules."
            }
            Self::Product => {
                "Persona: User & Product Lens. Examine real operator ergonomics: cognitive load, \
                 interaction friction, discoverability, misleading defaults, or unintended user impact."
            }
            Self::Pragmatist => {
                "Persona: Pragmatic Engineer. Focus on regression risk, migration compatibility, \
                 debuggability, rollback safety, and effort-to-value trade-offs."
            }
            Self::Provocateur => {
                "Persona: Contrarian Challenger. Cut through inertia with one sharp, grounded question \
                 testing whether the current direction solves the right problem or misses a bolder alternative."
            }
        }
    }

    pub(crate) const fn label(self, locale: &str) -> &'static str {
        if matches!(locale.as_bytes(), [b'z', b'h', ..]) {
            match self {
                Self::RedTeam => "红队挑刺",
                Self::Minimalist => "极简拆解",
                Self::Architect => "全局推演",
                Self::Product => "体感视角",
                Self::Pragmatist => "务实落地",
                Self::Provocateur => "破壁反问",
            }
        } else {
            match self {
                Self::RedTeam => "Red Team",
                Self::Minimalist => "Minimalist",
                Self::Architect => "Architect",
                Self::Product => "User Lens",
                Self::Pragmatist => "Pragmatist",
                Self::Provocateur => "Contrarian",
            }
        }
    }
}

pub(crate) fn is_valid(id: &str) -> bool {
    Persona::from_id(id).is_some()
}

pub(crate) fn label_for(id: Option<&str>, locale: &str) -> Option<&'static str> {
    id.and_then(Persona::from_id).map(|p| p.label(locale))
}

fn random_u64() -> u64 {
    let bytes = Uuid::new_v4();
    u64::from_le_bytes(bytes.as_bytes()[..8].try_into().expect("uuid bytes"))
}

fn pick_weighted<T: Copy>(pool: &[T], seed: u64, preferred: impl Fn(T) -> bool) -> T {
    let weight = |candidate| if preferred(candidate) { 3 } else { 2 };
    let total = pool.iter().copied().map(weight).sum::<u64>();
    let mut draw = seed % total;
    for &candidate in pool {
        let slots = weight(candidate);
        if draw < slots {
            return candidate;
        }
        draw -= slots;
    }
    unreachable!("draw must fall within the pool's total weight")
}

pub(crate) fn pick_single(recent_personas: &[&str]) -> Persona {
    pick_single_with(recent_personas, random_u64())
}

fn pick_single_with(recent_personas: &[&str], seed: u64) -> Persona {
    let avoid: Vec<Persona> = recent_personas
        .iter()
        .take(2)
        .filter_map(|id| Persona::from_id(id))
        .collect();
    let fresh: Vec<Persona> = ALL
        .iter()
        .copied()
        .filter(|candidate| !avoid.contains(candidate))
        .collect();
    let pool = if fresh.is_empty() {
        ALL.as_slice()
    } else {
        fresh.as_slice()
    };
    pick_weighted(pool, seed, |persona| persona == Persona::Provocateur)
}

pub(crate) fn pick_adversarial_pair(recent_personas: &[&str]) -> (Persona, Persona) {
    pick_adversarial_pair_with(recent_personas, random_u64())
}

fn pick_adversarial_pair_with(recent_personas: &[&str], seed: u64) -> (Persona, Persona) {
    let latest: Vec<Persona> = recent_personas
        .iter()
        .take(2)
        .filter_map(|id| Persona::from_id(id))
        .collect();
    let fresh: Vec<(Persona, Persona)> = ADVERSARIAL_PAIRS
        .iter()
        .copied()
        .filter(|(a, b)| !(latest.contains(a) && latest.contains(b)))
        .collect();
    let pool = if fresh.is_empty() {
        ADVERSARIAL_PAIRS.as_slice()
    } else {
        fresh.as_slice()
    };
    let (a, b) = pick_weighted(pool, seed, |(a, b)| {
        a == Persona::Provocateur || b == Persona::Provocateur
    });
    if ((seed >> 16) & 1) == 1 {
        (b, a)
    } else {
        (a, b)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_personas_round_trip_and_expose_directives_and_labels() {
        for persona in ALL {
            assert!(is_valid(persona.id()));
            assert_eq!(Persona::from_id(persona.id()), Some(persona));
            assert!(!persona.prompt_directive().trim().is_empty());
            assert!(!persona.label("zh-CN").trim().is_empty());
            assert!(!persona.label("en").trim().is_empty());
        }
        assert!(!is_valid("unknown"));
        assert!(!is_valid(""));
    }

    #[test]
    fn contrarian_has_three_slots_per_two_for_other_eligible_candidates() {
        let singles = (0..13)
            .filter(|&draw| pick_single_with(&[], draw) == Persona::Provocateur)
            .count();
        let pairs = (0..18)
            .filter(|&draw| {
                let (a, b) = pick_adversarial_pair_with(&[], draw);
                a == Persona::Provocateur || b == Persona::Provocateur
            })
            .count();
        assert_eq!(singles, 3);
        assert_eq!(pairs, 6);
    }

    #[test]
    fn single_picker_avoids_recent_personas() {
        let recent = ["red_team", "provocateur"];
        for seed in 0..32 {
            let chosen = pick_single_with(&recent, seed);
            assert_ne!(chosen, Persona::RedTeam);
            assert_ne!(chosen, Persona::Provocateur);
        }
    }

    #[test]
    fn adversarial_picker_always_returns_distinct_personas_and_rotates_pairs() {
        let recent = ["architect", "provocateur"];
        for seed in 0..64 {
            let (first, second) = pick_adversarial_pair_with(&recent, seed);
            assert_ne!(first, second);
            assert!(
                !((first == Persona::Architect && second == Persona::Provocateur)
                    || (first == Persona::Provocateur && second == Persona::Architect))
            );
        }
    }
}
