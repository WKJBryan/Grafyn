//! When a statement was true. A statement is a user record or a Constitution item. The user
//! says it is still true, no longer true or replaced; nothing here decides that by itself.

use super::constitution::{constitution_context_allowed, has_app_text, normalize_key_text};
use super::shared::shared_terms;
use super::TwinStore;
use crate::models::twin::{
    default_record_confidence, BeliefChange, ConstitutionItem, ConstitutionItemCreate,
    ConstitutionSetup, ConstitutionStatus, PromotionState, RecordLink, RecordLinkType,
    RecordOrigin, ShownConstitutionItem, StatementChange, UserRecord, UserRecordCreate, Validity,
    ValidityChange,
};
use anyhow::{bail, Context, Result};
use chrono::{DateTime, Utc};
use std::collections::{HashMap, HashSet};

const MAX_TWIN_BELIEF_CHANGES: usize = 3;

/// A statement with its exact copies. One change covers them all.
struct StatementGroup {
    text: String,
    records: Vec<UserRecord>,
    items: Vec<ConstitutionItem>,
}

impl StatementGroup {
    fn ids(&self) -> HashSet<String> {
        let records = self.records.iter().map(|record| record.id.clone());
        let items = self.items.iter().map(|item| item.id.clone());
        records.chain(items).collect()
    }

    fn validities(&self) -> impl Iterator<Item = &Validity> {
        let records = self.records.iter().map(|record| &record.validity);
        records.chain(self.items.iter().map(|item| &item.validity))
    }
}

/// The new statement, as a record, a Constitution item or both.
struct Replacement {
    text: String,
    record_id: Option<String>,
    item_id: Option<String>,
}

fn is_private(state: &PromotionState) -> bool {
    matches!(state, PromotionState::Private | PromotionState::NoTrain)
}

fn record_can_be_copy(record: &UserRecord) -> bool {
    !has_app_text(record) && record.promotion_state != PromotionState::Rejected
}

fn item_can_be_copy(item: &ConstitutionItem) -> bool {
    !matches!(
        item.status,
        ConstitutionStatus::Rejected | ConstitutionStatus::NotMe
    )
}

fn setup_lines_mut<'a>(
    setup: &'a mut ConstitutionSetup,
    dimension: &str,
) -> Option<&'a mut Vec<String>> {
    match dimension {
        "values" => Some(&mut setup.values),
        "taste" => Some(&mut setup.tastes),
        "constraints" => Some(&mut setup.constraints),
        "somatic" => Some(&mut setup.somatic_cues),
        "action_tendency" => Some(&mut setup.action_tendencies),
        _ => None,
    }
}

impl TwinStore {
    fn statement_group(
        &self,
        id: &str,
        items: &[ConstitutionItem],
        now: DateTime<Utc>,
    ) -> Result<StatementGroup> {
        let (text, validity) = match self.record_cache.get(id) {
            Some(record) => (&record.content, &record.validity),
            None => items
                .iter()
                .find(|item| item.id == id)
                .map(|item| (&item.claim, &item.validity))
                .with_context(|| format!("Twin statement not found: {id}"))?,
        };
        let key = normalize_key_text(text);
        // Copies that ended in one change share its time. Another record with this text can
        // have ended at another time, or be true again.
        let same_state = |other: &Validity| {
            other.is_current(now) == validity.is_current(now)
                && (validity.is_current(now)
                    || other.last_recorded_at() == validity.last_recorded_at())
        };
        Ok(StatementGroup {
            text: text.clone(),
            records: self
                .record_cache
                .values()
                .filter(|record| {
                    record.id == id
                        || (record_can_be_copy(record)
                            && normalize_key_text(&record.content) == key
                            && same_state(&record.validity))
                })
                .cloned()
                .collect(),
            items: items
                .iter()
                .filter(|item| {
                    item.id == id
                        || (item_can_be_copy(item)
                            && !self.is_retired_copy(item)
                            && normalize_key_text(&item.claim) == key
                            && same_state(&item.validity))
                })
                .cloned()
                .collect(),
        })
    }

    /// Adds one entry to the history of every statement in the group.
    fn write_validity(
        &mut self,
        group: StatementGroup,
        next: impl Fn(&Validity, bool) -> ValidityChange,
    ) -> Result<usize> {
        let count = group.records.len() + group.items.len();
        for mut record in group.records {
            let change = next(&record.validity, false);
            record.updated_at = change.recorded_at;
            record.validity.apply(change);
            self.save_record(record)?;
        }
        for mut item in group.items {
            let change = next(&item.validity, true);
            item.updated_at = change.recorded_at;
            item.validity.apply(change);
            self.write_constitution_file(&item)?;
        }
        Ok(count)
    }

    /// Applies what the user said about a statement to it and its exact copies. Returns how
    /// many statements that were.
    pub fn change_statement(&mut self, id: &str, change: StatementChange) -> Result<usize> {
        Self::validate_file_id(id)?;
        self.ensure_record_cache()?;
        let items = self.list_constitution_items()?;
        let group = self.statement_group(id, &items, Utc::now())?;

        let end = match &change {
            StatementChange::StillTrue { .. } => None,
            StatementChange::NoLongerTrue { valid_until, .. } => *valid_until,
            StatementChange::Replaced { changed_on, .. } => *changed_on,
        };
        let starts = group
            .validities()
            .filter_map(|validity| validity.valid_from);
        if end.is_some_and(|end| starts.max().is_some_and(|start| start > end)) {
            bail!("The end date is before the start date");
        }

        // The new statement first: a failure after it leaves both true, and nothing is lost.
        let replacement = match &change {
            StatementChange::Replaced {
                changed_on,
                new_text,
                statement_id,
                ..
            } => Some(self.settle_replacement(
                &group,
                &items,
                *changed_on,
                new_text.as_deref(),
                statement_id.as_deref(),
            )?),
            _ => None,
        };
        self.link_replacement(&group, replacement.as_ref())?;
        self.update_setup_lines(&group, &change, replacement.as_ref())?;

        let recorded_at = Utc::now();
        self.write_validity(group, |old, is_item| match &change {
            StatementChange::StillTrue { valid_from } => ValidityChange {
                recorded_at,
                valid_from: *valid_from,
                valid_until: None,
                ended: false,
                replaced_by: None,
                why: None,
            },
            StatementChange::NoLongerTrue { why, .. } | StatementChange::Replaced { why, .. } => {
                ValidityChange {
                    recorded_at,
                    valid_from: old.valid_from,
                    valid_until: end,
                    ended: true,
                    replaced_by: replacement.as_ref().and_then(|new| {
                        let (own, other) = if is_item {
                            (&new.item_id, &new.record_id)
                        } else {
                            (&new.record_id, &new.item_id)
                        };
                        own.clone().or_else(|| other.clone())
                    }),
                    why: why.clone().filter(|why| !why.trim().is_empty()),
                }
            }
        })
    }

    /// Creates the new statement from the user's text, or takes the one they picked. It counts
    /// as endorsed, except when the old one is private: then its text could tell the old one.
    fn settle_replacement(
        &mut self,
        group: &StatementGroup,
        items: &[ConstitutionItem],
        changed_on: Option<DateTime<Utc>>,
        new_text: Option<&str>,
        statement_id: Option<&str>,
    ) -> Result<Replacement> {
        let old_ids = group.ids();
        let private_ids = self.private_ids(items, &self.list_action_gaps()?)?;
        let no_train = group
            .records
            .iter()
            .any(|record| record.promotion_state == PromotionState::NoTrain)
            || group
                .items
                .iter()
                .any(|item| item.status == ConstitutionStatus::NoTrain);
        let mut state = if !old_ids.is_disjoint(&private_ids) {
            if no_train {
                PromotionState::NoTrain
            } else {
                PromotionState::Private
            }
        } else {
            PromotionState::Endorsed
        };

        let new_text = new_text.map(str::trim).filter(|text| !text.is_empty());
        let picked = match (new_text, statement_id) {
            (Some(_), None) => None,
            (None, Some(id)) => Some(self.statement_group(id, items, Utc::now())?),
            _ => bail!("Write the new text or pick a statement"),
        };
        let text = match (&picked, new_text) {
            (Some(picked), _) => picked.text.clone(),
            (None, text) => text.unwrap_or_default().to_string(),
        };
        if normalize_key_text(&text) == normalize_key_text(&group.text) {
            bail!("The new statement has the same text as the old one");
        }

        let mut replacement = Replacement {
            text,
            record_id: None,
            item_id: None,
        };
        if let (Some(picked), Some(id)) = (&picked, statement_id) {
            let known = group
                .validities()
                .any(|validity| validity.replaced_by() == Some(id));
            if picked
                .validities()
                .any(|validity| validity.has_ended(Utc::now()))
                && !known
            {
                bail!("Pick a statement that is true now");
            }
            let mut ends = picked.validities().filter_map(|v| v.valid_until);
            if changed_on.is_some_and(|start| ends.any(|end| end < start)) {
                bail!("The new statement ended before that date");
            }
            let record = picked.records.iter().find(|record| record.id == id);
            let record = record.or_else(|| picked.records.first());
            if let Some(record) = record {
                replacement.record_id = Some(record.id.clone());
                if is_private(&record.promotion_state) {
                    state = record.promotion_state.clone();
                } else if !known && record.promotion_state != state {
                    let reason = "Replaces an earlier statement".to_string();
                    self.set_user_record_promotion(&record.id, state.clone(), Some(reason))?;
                }
            }
            replacement.item_id = picked.items.first().map(|item| item.id.clone());
        } else if let Some(old) = group.records.first() {
            let record = self.create_user_record(UserRecordCreate {
                kind: old.kind.clone(),
                content: replacement.text.clone(),
                evidence_refs: Vec::new(),
                confidence: default_record_confidence(),
                origin: RecordOrigin::User,
                promotion_state: Some(state.clone()),
                valid_from: None,
                valid_until: None,
                links: Vec::new(),
                metadata: HashMap::new(),
            })?;
            replacement.record_id = Some(record.id);
        }

        let status = match state {
            PromotionState::NoTrain => ConstitutionStatus::NoTrain,
            PromotionState::Private => ConstitutionStatus::Private,
            _ => ConstitutionStatus::Active,
        };
        let existing = replacement.item_id.clone();
        if let Some(mut item) = existing.and_then(|id| items.iter().find(|i| i.id == id).cloned()) {
            if item.status == ConstitutionStatus::Candidate
                || (status != ConstitutionStatus::Active
                    && constitution_context_allowed(&item.status))
            {
                item.status = status;
                item.updated_at = Utc::now();
                self.write_constitution_file(&item)?;
            }
        } else if let Some(old) = group.items.first() {
            let from_setup = group.items.iter().find(|item| is_from_setup(item));
            let old = from_setup.unwrap_or(old);
            let item = self.create_constitution_item(ConstitutionItemCreate {
                claim: replacement.text.clone(),
                dimension: old.dimension.clone(),
                scope: old.scope.clone(),
                priority: old.priority,
                confidence: old.confidence,
                status,
                evidence_refs: Vec::new(),
                tensions: Vec::new(),
                linked_record_ids: replacement.record_id.iter().cloned().collect(),
                source: Some(
                    if is_from_setup(old) {
                        "guided_setup"
                    } else {
                        "owner"
                    }
                    .to_string(),
                ),
            })?;
            replacement.item_id = Some(item.id);
        }

        if changed_on.is_some() {
            let new_id = replacement
                .record_id
                .as_ref()
                .or(replacement.item_id.as_ref());
            let new_id = new_id.context("The new statement was not created")?;
            let items = self.list_constitution_items()?;
            let mut new = self.statement_group(new_id, &items, Utc::now())?;
            new.records
                .retain(|record| record.validity.valid_from != changed_on);
            new.items
                .retain(|item| item.validity.valid_from != changed_on);
            let recorded_at = Utc::now();
            self.write_validity(new, |old, _| ValidityChange {
                recorded_at,
                valid_from: changed_on,
                valid_until: old.valid_until,
                ended: old.last().is_some_and(|last| last.ended),
                replaced_by: old.last().and_then(|last| last.replaced_by.clone()),
                why: old.last().and_then(|last| last.why.clone()),
            })?;
        }
        Ok(replacement)
    }

    /// `Supersedes` links say what holds now, so an undone or changed replacement loses its own.
    fn link_replacement(
        &mut self,
        group: &StatementGroup,
        replacement: Option<&Replacement>,
    ) -> Result<()> {
        let old_ids = group.ids();
        let new_id = replacement.and_then(|new| new.record_id.clone());
        for mut record in self.record_cache.values().cloned().collect::<Vec<_>>() {
            let mut links = record.links.clone();
            links.retain(|link| {
                link.relation != RecordLinkType::Supersedes
                    || !old_ids.contains(&link.target_record_id)
            });
            if new_id.as_ref() == Some(&record.id) {
                links.extend(group.records.iter().map(|old| RecordLink {
                    relation: RecordLinkType::Supersedes,
                    target_record_id: old.id.clone(),
                }));
            }
            if links != record.links {
                record.links = links;
                self.save_record(record)?;
            }
        }
        Ok(())
    }

    /// Keeps the setup form equal to the principles that came from it. Without this the next
    /// Save of the form would bring a closed one back.
    fn update_setup_lines(
        &self,
        group: &StatementGroup,
        change: &StatementChange,
        replacement: Option<&Replacement>,
    ) -> Result<()> {
        let mut setup = self.get_constitution_setup()?;
        let mut changed = false;
        for item in group.items.iter().filter(|item| is_from_setup(item)) {
            let Some(lines) = setup_lines_mut(&mut setup, &item.dimension) else {
                continue;
            };
            let old_lines = lines.clone();
            let key = normalize_key_text(&item.claim);
            let position = lines
                .iter()
                .position(|line| normalize_key_text(line) == key);
            let wanted = match change {
                StatementChange::StillTrue { .. } => Some(&item.claim),
                _ => replacement.map(|new| &new.text),
            };
            lines.retain(|line| normalize_key_text(line) != key);
            if let Some(wanted) = wanted {
                if !lines.contains(wanted) {
                    lines.insert(
                        position.unwrap_or(lines.len()).min(lines.len()),
                        wanted.clone(),
                    );
                }
            }
            changed |= *lines != old_lines;
        }
        if changed {
            setup.updated_at = Some(Utc::now());
            self.write_pretty_json(&self.setup_path, &setup)?;
        }
        Ok(())
    }

    /// Every statement that ended by the user's word, one per group of copies. A change with an
    /// excluded or rejected statement on either side is left out.
    pub(super) fn belief_changes(
        &self,
        items: &[ConstitutionItem],
        excluded_ids: &HashSet<String>,
    ) -> Vec<BeliefChange> {
        let now = Utc::now();
        // Records first and in a fixed order, so a change keeps its id from export to export.
        let mut records = self
            .record_cache
            .values()
            .filter(|record| record.promotion_state != PromotionState::Rejected)
            .map(|record| (&record.id, &record.content, &record.validity))
            .collect::<Vec<_>>();
        records.sort_by_key(|(id, ..)| *id);
        let mut from_items = items
            .iter()
            .filter(|item| item_can_be_copy(item))
            .map(|item| (&item.id, &item.claim, &item.validity))
            .collect::<Vec<_>>();
        from_items.sort_by_key(|(id, ..)| *id);
        let mut statements = records;
        statements.extend(from_items);
        statements.retain(|(id, ..)| !excluded_ids.contains(*id));
        let by_id = statements
            .iter()
            .map(|(id, text, validity)| (id.as_str(), (*text, *validity)))
            .collect::<HashMap<_, _>>();

        let mut seen = HashSet::new();
        let mut changes = Vec::new();
        for (id, text, validity) in &statements {
            let Some(last) = validity.last().filter(|_| validity.has_ended(now)) else {
                continue;
            };
            let new = match validity.replaced_by() {
                None => None,
                Some(new_id) => match by_id.get(new_id) {
                    Some(new) => Some((new_id, *new)),
                    None => continue,
                },
            };
            if !seen.insert((normalize_key_text(text), last.recorded_at)) {
                continue;
            }
            changes.push(BeliefChange {
                old_id: id.to_string(),
                old_text: text.to_string(),
                new_id: new.map(|(id, _)| id.to_string()),
                new_text: new.map(|(_, (text, _))| text.clone()),
                new_is_current: new.is_some_and(|(_, (_, validity))| validity.is_current(now)),
                changed_on: validity.valid_until,
                recorded_at: validity.end_recorded_at().unwrap_or(last.recorded_at),
                why: last.why.clone(),
            });
        }
        changes
    }

    /// The changes of mind that fit the question and have a reason. Without one, a change shows
    /// nothing of how the user thinks.
    pub(super) fn select_belief_changes(
        &self,
        items: &[ConstitutionItem],
        hidden_ids: &HashSet<String>,
        query: &str,
    ) -> Vec<BeliefChange> {
        let mut changes = self
            .belief_changes(items, hidden_ids)
            .into_iter()
            .filter_map(|change| {
                let why = change.why.as_deref()?;
                let new_text = change.new_text.as_deref().unwrap_or_default();
                let score = shared_terms(query, &format!("{} {new_text} {why}", change.old_text));
                (score > 0).then_some((score, change))
            })
            .collect::<Vec<_>>();
        changes.sort_by(|(a_score, a), (b_score, b)| {
            b_score
                .cmp(a_score)
                .then_with(|| b.recorded_at.cmp(&a.recorded_at))
        });
        changes.truncate(MAX_TWIN_BELIEF_CHANGES);
        changes.into_iter().map(|(_, change)| change).collect()
    }

    /// How many statements that are true now have each text, for `other_copies`.
    pub(super) fn current_text_counts(
        &self,
        items: &[ConstitutionItem],
        now: DateTime<Utc>,
    ) -> HashMap<String, usize> {
        let mut counts = HashMap::new();
        let records = self
            .record_cache
            .values()
            .filter(|record| record_can_be_copy(record) && record.validity.is_current(now))
            .map(|record| &record.content);
        let items = items
            .iter()
            .filter(|item| item_can_be_copy(item) && item.validity.is_current(now))
            .map(|item| &item.claim);
        for text in records.chain(items) {
            *counts.entry(normalize_key_text(text)).or_default() += 1;
        }
        counts
    }

    /// The Constitution items for the workspace, with what it cannot work out itself.
    pub fn list_constitution_for_review(&mut self) -> Result<Vec<ShownConstitutionItem>> {
        let items = self.list_shown_constitution_items()?;
        let now = Utc::now();
        let counts = self.current_text_counts(&items, now);
        Ok(items
            .into_iter()
            .map(|item| ShownConstitutionItem {
                has_ended: item.validity.has_ended(now),
                copies: other_copies(&counts, &item.claim, &item.validity, now),
                item,
            })
            .collect())
    }
}

/// How many other statements a change to this one covers. An ended one says nothing here.
pub(super) fn other_copies(
    counts: &HashMap<String, usize>,
    text: &str,
    validity: &Validity,
    now: DateTime<Utc>,
) -> usize {
    let count = counts.get(&normalize_key_text(text)).copied();
    count
        .filter(|_| validity.is_current(now))
        .map_or(0, |count| count.saturating_sub(1))
}

fn is_from_setup(item: &ConstitutionItem) -> bool {
    item.source.as_deref() == Some("guided_setup")
}

#[cfg(test)]
mod tests;
