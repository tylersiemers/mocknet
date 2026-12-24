//! Built-in profiles: those that come with MockNet. At each start they are
//! brought up to date, with the user's changes on top.

use std::collections::{BTreeMap, BTreeSet};

use mocknet_core::{ProfileError, ProfileSource, compare_profiles, merge_profiles};
use serde::Serialize;
use tracing::{info, warn};
use utoipa::ToSchema;

use crate::store::{Contents, StoredProfile};

/// How a built-in profile differs from the version that comes with MockNet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum BuiltInState {
    /// It has no changes by the user.
    Unchanged,
    /// The user changed it. Updates keep these changes.
    Edited,
    /// The user has a profile of their own with this name, which updates leave
    /// alone.
    Replaced,
    /// The user deleted it, or it could not be added.
    Missing,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct BuiltInProfile {
    pub name: String,
    pub state: BuiltInState,
    /// The version of this release would break a device or another profile, or
    /// does not fit the user's changes. MockNet keeps the earlier version and
    /// tries again at the next start.
    pub update_skipped: bool,
}

/// The built-in profiles of this release: YAML by name.
pub type Shipped = BTreeMap<String, String>;

/// Compares a profile, if there is one, with the version of this release.
pub fn describe(name: &str, shipped: &str, stored: Option<(&str, Option<&str>)>) -> BuiltInProfile {
    let (state, update_skipped) = match stored {
        None => (BuiltInState::Missing, false),
        Some((_, None)) => (BuiltInState::Replaced, false),
        Some((yaml, Some(base))) if yaml == base => (BuiltInState::Unchanged, base != shipped),
        Some((_, Some(base))) => (BuiltInState::Edited, base != shipped),
    };
    BuiltInProfile {
        name: name.to_owned(),
        state,
        update_skipped,
    }
}

/// What the built-in profiles were before MockNet remembered which version a
/// profile started from. Later versions need not be added.
const EARLIER: [(&str, &str); 4] = [
    (
        "cisco-ios",
        include_str!("../migrations/earlier-profiles/cisco-ios.yaml"),
    ),
    (
        "mynewos",
        include_str!("../migrations/earlier-profiles/mynewos.yaml"),
    ),
    (
        "mynewos-edge",
        include_str!("../migrations/earlier-profiles/mynewos-edge.yaml"),
    ),
    (
        "nokia-sros",
        include_str!("../migrations/earlier-profiles/nokia-sros.yaml"),
    ),
];

/// Finds out which profiles of an older database are built-in ones, and which
/// version each started from.
pub fn find_bases(contents: &mut Contents) {
    for (name, earlier) in EARLIER {
        let stored = contents.profiles.iter_mut().find(|p| p.name == name);
        let Some(stored) = stored else {
            // Every database had it at first.
            contents.deleted_profiles.insert(name.to_owned());
            continue;
        };
        stored.base = closest(&earlier_versions(earlier, &stored.yaml), &stored.yaml);
    }
    contents.bases_known = true;
}

/// The version with the fewest differences, unless even that one has little in
/// common with the profile.
fn closest(versions: &[String], yaml: &str) -> Option<String> {
    if let Some(same) = versions.iter().find(|version| *version == yaml) {
        return Some(same.clone());
    }
    let mine = ProfileSource::from_yaml(yaml).ok()?;
    let compared = versions.iter().filter_map(|version| {
        let version_source = ProfileSource::from_yaml(version).ok()?;
        let whole = compare_profiles(&version_source, &version_source).ok()?;
        let shared = compare_profiles(&version_source, &mine).ok()?;
        (shared.same * 2 >= whole.same).then_some((shared.different, version))
    });
    let (_, version) = compared.min_by_key(|(different, _)| *different)?;
    Some(version.clone())
}

/// The latest version first. Older ones lacked `ansible_network_os`, and one
/// had a different copyright notice.
fn earlier_versions(latest: &str, stored: &str) -> Vec<String> {
    let mut versions = vec![latest.to_owned()];
    versions.extend(with_notice_of(latest, stored));
    for version in versions.clone() {
        let lines = version.split_inclusive('\n');
        let lines = lines.filter(|line| !line.starts_with("ansible_network_os:"));
        versions.push(lines.collect());
    }
    versions
}

/// `latest` with the two lines of the notice that the stored profile has, so
/// that this repository need not contain the older one.
fn with_notice_of(latest: &str, stored: &str) -> Option<String> {
    let (second_start, mut lines) = ("All rights reserved. ", latest.lines());
    let first = lines.find(|line| line.ends_with(" MockData."))?.trim();
    let second = lines.next()?.trim();
    let older = first.replace(" MockData.", " Nokia.");
    let mut stored = stored.lines().map(str::trim);
    stored.find(|line| *line == older)?;
    let older_second = stored
        .next()
        .filter(|line| line.starts_with(second_start))?;
    let version = latest.replacen(first, &older, 1);
    Some(version.replacen(second, older_second, 1))
}

/// A built-in profile that this release adds or changes.
#[derive(Debug, Clone)]
struct Update {
    profile: StoredProfile,
    /// Where the user's version was kept although the release changed it.
    kept: Vec<String>,
}

/// Brings the built-in profiles up to date. `check` tells whether profiles
/// compile and suit every device; what does not pass stays as it was. Returns
/// the profiles that changed.
pub fn update<E: std::fmt::Display>(
    contents: &mut Contents,
    shipped: &Shipped,
    mut check: impl FnMut(&[StoredProfile]) -> Result<(), E>,
) -> Vec<StoredProfile> {
    let mut profiles: BTreeMap<String, StoredProfile> = contents
        .profiles
        .drain(..)
        .map(|profile| (profile.name.clone(), profile))
        .collect();
    let updates = plan(&profiles, &contents.deleted_profiles, shipped);
    let mut applied = Vec::new();
    // Checking everything at once is quick and nearly always enough. Otherwise
    // halves are tried, down to the profiles that are the problem.
    let mut waiting = vec![updates];
    let mut sound = None;
    while let Some(mut group) = waiting.pop() {
        if group.is_empty() {
            continue;
        }
        let mut trial = profiles.clone();
        let changed = group.iter().map(|update| update.profile.clone());
        trial.extend(changed.map(|profile| (profile.name.clone(), profile)));
        let all: Vec<StoredProfile> = trial.values().cloned().collect();
        let Err(error) = check(&all) else {
            profiles = trial;
            applied.extend(group);
            continue;
        };
        // If the profiles have a problem without any update, no part can pass.
        let sound = *sound.get_or_insert_with(|| {
            let all: Vec<StoredProfile> = profiles.values().cloned().collect();
            check(&all).is_ok()
        });
        if group.len() == 1 || !sound {
            for update in group {
                warn!(
                    "built-in profile {:?} is not updated, because the new version does not fit: {error}",
                    update.profile.name
                );
            }
            continue;
        }
        let second = group.split_off(split(&group, &trial));
        waiting.push(second);
        waiting.push(group);
    }
    for update in &applied {
        let name = &update.profile.name;
        if !update.kept.is_empty() {
            let kept = update.kept.join(", ");
            info!(
                "built-in profile {name:?} has a new version, but these stay as you changed them: {kept}"
            );
        }
    }
    if !applied.is_empty() {
        info!("{} built-in profiles are new or updated", applied.len());
    }
    contents.profiles = profiles.into_values().collect();
    applied.into_iter().map(|update| update.profile).collect()
}

/// Where to divide a group. Profiles that extend each other may only work
/// together, so they stay together as long as possible.
fn split(group: &[Update], all: &BTreeMap<String, StoredProfile>) -> usize {
    let root = |update: &Update| lineage(&update.profile.name, all).last().cloned();
    let half = group.len() / 2;
    let boundaries = (1..group.len()).filter(|i| root(&group[*i - 1]) != root(&group[*i]));
    boundaries.min_by_key(|i| i.abs_diff(half)).unwrap_or(half)
}

/// A profile and its parents, nearest first.
fn lineage(name: &str, profiles: &BTreeMap<String, StoredProfile>) -> Vec<String> {
    let mut names = vec![name.to_owned()];
    let parent = |name: &str| {
        let source = ProfileSource::from_yaml(&profiles.get(name)?.yaml).ok()?;
        source.extends().map(str::to_owned)
    };
    while let Some(next) = names.last().and_then(|name| parent(name)) {
        if names.contains(&next) {
            break;
        }
        names.push(next);
    }
    names
}

/// The updates that this release has, related profiles next to each other and
/// parents first.
fn plan(
    stored: &BTreeMap<String, StoredProfile>,
    deleted: &BTreeSet<String>,
    shipped: &Shipped,
) -> Vec<Update> {
    let mut updates = Vec::new();
    for (name, new) in shipped {
        let update = match stored.get(name) {
            None if deleted.contains(name) => continue,
            None => Ok(Update {
                profile: StoredProfile::built_in(name.clone(), new.clone()),
                kept: Vec::new(),
            }),
            Some(profile) => match &profile.base {
                Some(base) if base != new => updated(profile, base, new),
                // Up to date, or not a built-in one but the user's own.
                _ => continue,
            },
        };
        match update {
            Ok(update) => updates.push(update),
            Err(error) => warn!("built-in profile {name:?} is not updated: {error}"),
        }
    }
    let mut all = stored.clone();
    let new = updates.iter().map(|update| update.profile.clone());
    all.extend(new.map(|profile| (profile.name.clone(), profile)));
    updates.sort_by_cached_key(|update| {
        let mut names = lineage(&update.profile.name, &all);
        names.reverse();
        names
    });
    updates
}

fn updated(profile: &StoredProfile, base: &str, new: &str) -> Result<Update, ProfileError> {
    let (yaml, kept) = if profile.yaml == base {
        (new.to_owned(), Vec::new())
    } else {
        let merged = merge_profiles(base, &profile.yaml, new)?;
        (merged.yaml, merged.kept)
    };
    let profile = StoredProfile {
        name: profile.name.clone(),
        yaml,
        base: Some(new.to_owned()),
    };
    Ok(Update { profile, kept })
}
