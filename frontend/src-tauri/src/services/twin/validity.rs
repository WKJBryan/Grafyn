//! When a statement was true. A statement is a user record or a Constitution item. The user
//! says it is still true, no longer true or replaced; nothing here decides that by itself.

use super::constitution::{
    constitution_context_allowed, is_copy_of_any, is_ranking, normalize_key_text, PrivateIds,
};
use super::records::is_fixed_sentence;
use super::shared::{count_terms, shared_terms};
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
    /// The picked statement has an end already, so the setup form does not list it.
    has_end: bool,
    text: String,
    record_id: Option<String>,
    item_id: Option<String>,
}

fn is_private(state: &PromotionState) -> bool {
    matches!(state, PromotionState::Private | PromotionState::NoTrain)
}

fn record_can_be_copy(record: &UserRecord) -> bool {
    !is_ranking(record) && record.promotion_state != PromotionState::Rejected
}

fn item_can_be_copy(item: &ConstitutionItem) -> bool {
    !matches!(
        item.status,
        ConstitutionStatus::Rejected | ConstitutionStatus::NotMe
    )
}

fn setup_lists_mut(setup: &mut ConstitutionSetup) -> [(&'static str, &mut Vec<String>); 5] {
    [
        ("values", &mut setup.values),
        ("taste", &mut setup.tastes),
        ("constraints", &mut setup.constraints),
        ("somatic", &mut setup.somatic_cues),
        ("action_tendency", &mut setup.action_tendencies),
    ]
}

/// A text as one line of the setup form, which splits its entries at line breaks.
fn setup_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Equal statements change together when all are open, or when all got their end in the same
/// change. Another one with this text can have ended at another time, or be true again.
fn end_state(validity: &Validity) -> Option<Option<DateTime<Utc>>> {
    validity.has_end().then(|| validity.last_recorded_at())
}

/// The ids of the statements that one change covers, by text and `end_state`.
type CopiesByText = HashMap<(String, Option<Option<DateTime<Utc>>>), Vec<String>>;

impl TwinStore {
    /// Every statement that a change to an equal one can cover: its id, text and dates.
    fn possible_copies<'a>(
        &'a self,
        items: &'a [ConstitutionItem],
    ) -> impl Iterator<Item = (&'a String, &'a String, &'a Validity)> {
        let records = self.record_cache.values().filter(|r| record_can_be_copy(r));
        let items = items.iter();
        let items = items.filter(|item| item_can_be_copy(item) && !self.is_retired_copy(item));
        records
            .map(|record| (&record.id, &record.content, &record.validity))
            .chain(items.map(|item| (&item.id, &item.claim, &item.validity)))
    }

    fn statement_group(&self, id: &str, items: &[ConstitutionItem]) -> Result<StatementGroup> {
        let (text, validity) = match self.record_cache.get(id) {
            Some(record) => (&record.content, &record.validity),
            None => items
                .iter()
                .find(|item| item.id == id)
                .map(|item| (&item.claim, &item.validity))
                .with_context(|| format!("Twin statement not found: {id}"))?,
        };
        let key = normalize_key_text(text);
        let state = end_state(validity);
        let mut ids = self
            .possible_copies(items)
            .filter(|(_, text, validity)| {
                normalize_key_text(text) == key && end_state(validity) == state
            })
            .map(|(id, ..)| id.as_str())
            .collect::<HashSet<_>>();
        ids.insert(id);
        let records = self.record_cache.values();
        let records = records.filter(|record| ids.contains(record.id.as_str()));
        let items = items.iter().filter(|item| ids.contains(item.id.as_str()));
        Ok(StatementGroup {
            text: text.clone(),
            records: records.cloned().collect(),
            items: items.cloned().collect(),
        })
    }

    /// The statements that typed text does not continue, because the twin does not use them:
    /// it would be saved and have no effect. If the text itself is private there are none, so
    /// that a retry finds its first copy.
    fn unused_ids_for(
        &mut self,
        text: &str,
        items: &[ConstitutionItem],
    ) -> Result<HashSet<String>> {
        let gaps = self.list_action_gaps()?;
        let private = self.private_ids(items, &gaps)?;
        if is_copy_of_any(text, &private.user_texts) {
            return Ok(HashSet::new());
        }
        Ok(self.unused_ids(&private, items, &gaps))
    }

    /// An open statement with the text that the user typed as the new one. A save that failed
    /// can have made it already. The app's own sentences do not count: they are not the user's.
    fn open_statement_with(
        &mut self,
        text: &str,
        items: &[ConstitutionItem],
        changed_on: Option<DateTime<Utc>>,
    ) -> Result<Option<String>> {
        let unused_ids = self.unused_ids_for(text, items)?;
        let now = Utc::now();
        let key = normalize_key_text(text);
        let is_app_text = |id: &str| self.record_cache.get(id).is_some_and(is_fixed_sentence);
        let open = self
            .possible_copies(items)
            .filter(|(_, text, _)| normalize_key_text(text) == key)
            .filter(|(.., validity)| !validity.has_end())
            .filter(|(id, ..)| !is_app_text(id) && !unused_ids.contains(*id))
            .map(|(id, _, validity)| (id, validity))
            .collect::<Vec<_>>();
        // With a date, that date becomes its start. Without one, a planned copy is still
        // found so the caller can refuse it instead of making a second current statement.
        let pick = |only_current: bool| {
            open.iter()
                .filter(|(_, validity)| {
                    !only_current || changed_on.is_some() || validity.is_current(now)
                })
                .map(|(id, _)| *id)
                .min_by_key(|id| (!self.record_cache.contains_key(*id), *id))
                .cloned()
        };
        Ok(pick(true).or_else(|| pick(false)))
    }

    /// Adds one entry to the history of every statement in the group. The one the user chose
    /// comes last: if a write before it fails, saving again still finds the copies that are left.
    fn write_validity(
        &mut self,
        id: &str,
        mut group: StatementGroup,
        next: impl Fn(&Validity, bool) -> ValidityChange,
    ) -> Result<usize> {
        let count = group.records.len() + group.items.len();
        group.records.sort_by_key(|record| record.id == id);
        group.items.sort_by_key(|item| item.id == id);
        let chosen_is_item = group.items.last().is_some_and(|item| item.id == id);
        for write_items in [!chosen_is_item, chosen_is_item] {
            if write_items {
                for item in &mut group.items {
                    let change = next(&item.validity, true);
                    item.updated_at = change.recorded_at;
                    item.validity.apply(change);
                    self.write_constitution_file(item)?;
                }
            } else {
                for mut record in std::mem::take(&mut group.records) {
                    let change = next(&record.validity, false);
                    record.updated_at = change.recorded_at;
                    record.validity.apply(change);
                    self.save_record(record)?;
                }
            }
        }
        Ok(count)
    }

    /// Applies what the user said about a statement to it and its exact copies. Returns how
    /// many statements that were.
    pub fn change_statement(&mut self, id: &str, change: StatementChange) -> Result<usize> {
        Self::validate_file_id(id)?;
        self.ensure_record_cache()?;
        let items = self.list_constitution_items()?;
        let group = self.statement_group(id, &items)?;

        let end = match &change {
            StatementChange::StillTrue { .. } => None,
            StatementChange::NoLongerTrue { valid_until, .. } => *valid_until,
            StatementChange::Replaced { changed_on, .. } => *changed_on,
        };
        let starts = group
            .validities()
            .filter_map(|validity| validity.valid_from);
        if end.is_some_and(|end| starts.max().is_some_and(|start| start > end)) {
            bail!("The end date is before the start date of this statement or of a copy");
        }

        // The new statement first: a failure after it leaves both true, and nothing is lost.
        let mut replacement = None;
        let saved_replacement = self.saved_or_typed_replacement(&group, &change, &items)?;
        if let Some(new_id) = &saved_replacement {
            // The same change again, for its reason or its date. The new statement can have
            // changed since, and that stands. Only a corrected date moves its start.
            if group.validities().any(|old| old.valid_until != end) {
                let now = Utc::now();
                let new = self.statement_group(new_id, &items)?;
                let starts_later = |new: &Validity| new.valid_from.is_some_and(|start| start > now);
                if end.is_none()
                    && group.validities().any(|old| !old.has_ended(now))
                    && new.validities().all(starts_later)
                {
                    bail!("Give a date: the new statement has not started yet");
                }
                self.start_on(new_id, new, end)?;
            }
        } else {
            if let StatementChange::Replaced {
                changed_on,
                new_text,
                statement_id,
                ..
            } = &change
            {
                replacement = Some(self.settle_replacement(
                    id,
                    &group,
                    &items,
                    *changed_on,
                    new_text.as_deref(),
                    statement_id.as_deref(),
                )?);
            }
            self.link_replacement(&group, replacement.as_ref())?;
            self.update_setup_lines(&group, &change, replacement.as_ref())?;
        }

        let recorded_at = Utc::now();
        self.write_validity(id, group, |old, is_item| match &change {
            StatementChange::StillTrue { valid_from } => ValidityChange {
                recorded_at,
                valid_from: *valid_from,
                valid_until: None,
                ended: false,
                replaced_by: None,
                why: None,
                removed_from_setup: false,
            },
            StatementChange::NoLongerTrue { why, .. } | StatementChange::Replaced { why, .. } => {
                ValidityChange {
                    recorded_at,
                    valid_from: old.valid_from,
                    valid_until: end,
                    ended: true,
                    replaced_by: match &replacement {
                        Some(new) => {
                            let (own, other) = if is_item {
                                (&new.item_id, &new.record_id)
                            } else {
                                (&new.record_id, &new.item_id)
                            };
                            own.clone().or_else(|| other.clone())
                        }
                        None if saved_replacement.is_some() => {
                            old.replaced_by().map(str::to_string)
                        }
                        None => None,
                    },
                    why: why.clone().filter(|why| !why.trim().is_empty()),
                    removed_from_setup: false,
                }
            }
        })
    }

    /// Creates the new statement from the user's text, or takes the one they picked. It counts
    /// as endorsed, except when the old one is private, because its text could tell the old
    /// one, or when its own text is private somewhere else.
    fn settle_replacement(
        &mut self,
        old_id: &str,
        group: &StatementGroup,
        items: &[ConstitutionItem],
        changed_on: Option<DateTime<Utc>>,
        new_text: Option<&str>,
        statement_id: Option<&str>,
    ) -> Result<Replacement> {
        let private = self.private_ids(items, &self.list_action_gaps()?)?;
        let no_train = group
            .records
            .iter()
            .any(|record| record.promotion_state == PromotionState::NoTrain)
            || group
                .items
                .iter()
                .any(|item| item.status == ConstitutionStatus::NoTrain);
        let new_text = new_text.map(str::trim).filter(|text| !text.is_empty());
        let made_before;
        let statement_id = match (new_text, statement_id) {
            (Some(text), None) => {
                made_before = self.open_statement_with(text, items, changed_on)?;
                made_before.as_deref()
            }
            (None, Some(id)) => Some(id),
            _ => bail!("Write the new text or pick a statement"),
        };
        let picked = match statement_id {
            Some(id) => Some(self.statement_group(id, items)?),
            None => None,
        };
        let text = match (&picked, new_text) {
            (Some(picked), _) => picked.text.clone(),
            (None, text) => text.unwrap_or_default().to_string(),
        };
        if normalize_key_text(&text) == normalize_key_text(&group.text) {
            bail!("The new statement has the same text as the old one");
        }
        let mut state = if private.ids.contains(old_id) && no_train {
            PromotionState::NoTrain
        } else if private.ids.contains(old_id)
            // What a private case says stays hidden while that mark is on, and no longer.
            || is_copy_of_any(&text, &private.user_texts) && !private.cases.words_are_in(&text)
        {
            PromotionState::Private
        } else {
            PromotionState::Endorsed
        };

        let mut replacement = Replacement {
            has_end: picked
                .as_ref()
                .is_some_and(|new| new.validities().all(Validity::has_end)),
            text,
            record_id: None,
            item_id: None,
        };
        let mut dates = Validity::default();
        if let (Some(picked), Some(id)) = (&picked, statement_id) {
            // With a date, that date becomes its start.
            let now = Utc::now();
            let is_current = |v: &Validity| v.is_current(now);
            if picked.validities().any(|v| v.has_ended(now))
                || (changed_on.is_none() && !picked.validities().any(is_current))
            {
                if new_text.is_some() {
                    bail!("Give a date: the new statement has not started yet");
                }
                bail!("Pick a statement that is true now");
            }
            check_start(picked, changed_on)?;
            let record = picked.records.iter().find(|record| record.id == id);
            // The app's private sentence does not make the user's own principle private.
            let is_usable =
                |r: &&UserRecord| !is_fixed_sentence(r) || !is_private(&r.promotion_state);
            let record = record.or_else(|| picked.records.iter().find(is_usable));
            if let Some(record) = record {
                replacement.record_id = Some(record.id.clone());
                dates = record.validity.clone();
                if is_private(&record.promotion_state) {
                    state = record.promotion_state.clone();
                } else if record.promotion_state != state {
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
            let mut item = self.create_constitution_item(ConstitutionItemCreate {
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
            if dates.last().is_some() {
                item.validity = dates;
                self.write_constitution_file(&item)?;
            }
            replacement.item_id = Some(item.id);
        }

        let new_id = replacement
            .record_id
            .as_ref()
            .or(replacement.item_id.as_ref());
        let new_id = new_id.context("The new statement was not created")?;
        let items = self.list_constitution_items()?;
        let new = self.statement_group(new_id, &items)?;
        self.start_on(new_id, new, changed_on)?;
        Ok(replacement)
    }

    /// Makes the day of the change the start of the new statement, when that day is known.
    fn start_on(
        &mut self,
        id: &str,
        mut new: StatementGroup,
        changed_on: Option<DateTime<Utc>>,
    ) -> Result<()> {
        if changed_on.is_none() {
            return Ok(());
        }
        check_start(&new, changed_on)?;
        new.records
            .retain(|record| record.validity.valid_from != changed_on);
        new.items
            .retain(|item| item.validity.valid_from != changed_on);
        let recorded_at = Utc::now();
        self.write_validity(id, new, |old, _| ValidityChange {
            recorded_at,
            valid_from: changed_on,
            valid_until: old.valid_until,
            ended: old.last().is_some_and(|last| last.ended),
            replaced_by: old.last().and_then(|last| last.replaced_by.clone()),
            why: old.last().and_then(|last| last.why.clone()),
            removed_from_setup: old.was_removed_from_setup(),
        })?;
        Ok(())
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

    /// Keeps the setup form equal to what is true. Without this the next Save of the form would
    /// bring a closed statement back.
    fn update_setup_lines(
        &self,
        group: &StatementGroup,
        change: &StatementChange,
        replacement: Option<&Replacement>,
    ) -> Result<()> {
        let mut setup = self.get_constitution_setup()?;
        let had_end = group.validities().all(Validity::has_end);
        let from_setup = group.items.iter().find(|item| is_from_setup(item));
        // One that already has an end is not in the form, just like one that gets it now.
        let new_text = replacement.filter(|new| !new.has_end).map(|new| &new.text);
        let mut line = match change {
            StatementChange::StillTrue { .. } => had_end.then_some(&group.text),
            _ => new_text,
        };
        let has_text = |lines: &[String], text: &str| {
            let key = normalize_key_text(text);
            lines
                .iter()
                .position(|line| normalize_key_text(line) == key)
        };
        let mut changed = false;
        // Any list can hold the text: an item from a note has no list of its own, and Setup
        // makes no item where another has the text. After the statement got its end, a line
        // with its text is one that the user typed again.
        if !had_end && !matches!(change, StatementChange::StillTrue { .. }) {
            for (_, lines) in setup_lists_mut(&mut setup) {
                let Some(position) = has_text(lines, &group.text) else {
                    continue;
                };
                let key = normalize_key_text(&group.text);
                lines.retain(|line| normalize_key_text(line) != key);
                if let Some(text) = new_text {
                    if has_text(lines, text).is_none() {
                        lines.insert(position.min(lines.len()), setup_line(text));
                    }
                }
                line = None;
                changed = true;
            }
        }
        if let (Some(text), Some(item)) = (line, from_setup) {
            for (dimension, lines) in setup_lists_mut(&mut setup) {
                if dimension == item.dimension && has_text(lines, text).is_none() {
                    lines.push(setup_line(text));
                    changed = true;
                }
            }
        }
        if changed {
            setup.updated_at = Some(Utc::now());
            self.write_pretty_json(&self.setup_path, &setup)?;
        }
        Ok(())
    }

    /// Every statement that ended by the user's word, one per group of copies. A change with an
    /// excluded or rejected statement on either side is left out, and so is one with a private
    /// text: every copy has the reason, also a copy that is not private itself. The text of a
    /// ranking says nothing about another one, so there only a private statement that took part
    /// in the same change counts.
    pub(super) fn belief_changes(
        &self,
        items: &[ConstitutionItem],
        excluded_ids: &HashSet<String>,
        private: &PrivateIds,
    ) -> Vec<BeliefChange> {
        let now = Utc::now();
        // A ranking and the principles that ended with it have the same time of recording.
        let records = self.record_cache.values().map(|r| (&r.id, &r.validity));
        let private_changes = records
            .chain(items.iter().map(|item| (&item.id, &item.validity)))
            .filter(|(id, _)| private.ids.contains(*id))
            .flat_map(|(_, validity)| &validity.validity_history)
            .map(|change| change.recorded_at)
            .collect::<HashSet<_>>();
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
        let is_ranking = |id: &String| self.record_cache.get(id).is_some_and(is_ranking);
        statements.retain(|(id, text, validity)| {
            let is_private = if is_ranking(id) {
                let mut history = validity.validity_history.iter();
                history.any(|change| private_changes.contains(&change.recorded_at))
            } else {
                is_copy_of_any(text, &private.texts)
            };
            !excluded_ids.contains(*id) && !is_private
        });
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
            if last.removed_from_setup {
                continue;
            }
            let why = last.why.as_deref().unwrap_or_default();
            // Many changes have the reason "I changed my mind.".
            let is_private = if count_terms(why) < 3 {
                private.cases.words_are_in(why) || is_copy_of_any(why, &private.user_texts)
            } else {
                private.words_are_in(why)
            };
            if is_private {
                continue;
            }
            let new = match validity.replaced_by() {
                None => None,
                Some(new_id) => match by_id.get(new_id) {
                    // Perhaps a typo, so no file and no prompt has its text.
                    Some((_, new)) if new.was_removed_from_setup() => None,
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
    /// nothing of how the user thinks. A text that is true again is not shown as the past.
    pub(super) fn select_belief_changes(
        &self,
        items: &[ConstitutionItem],
        hidden_ids: &HashSet<String>,
        private: &PrivateIds,
        query: &str,
    ) -> Vec<BeliefChange> {
        let now = Utc::now();
        let current = self
            .possible_copies(items)
            .filter(|(.., validity)| validity.is_current(now))
            .map(|(_, text, _)| normalize_key_text(text))
            .collect::<HashSet<_>>();
        let is_current = |text: &str| current.contains(&normalize_key_text(text));
        let mut changes = self
            .belief_changes(items, hidden_ids, private)
            .into_iter()
            .filter(|change| !is_current(&change.old_text))
            .filter_map(|mut change| {
                change.new_is_current |= change.new_text.as_deref().is_some_and(is_current);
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

    /// For `other_copies`.
    pub(super) fn copies_by_text(&self, items: &[ConstitutionItem]) -> CopiesByText {
        let mut copies = CopiesByText::new();
        for (id, text, validity) in self.possible_copies(items) {
            let key = (normalize_key_text(text), end_state(validity));
            copies.entry(key).or_default().push(id.clone());
        }
        copies
    }

    /// The saved replacement, also when the user typed its text again. If it has ended since, is
    /// gone or is not used, typing it makes a new statement, as for any other text.
    fn saved_or_typed_replacement(
        &mut self,
        group: &StatementGroup,
        change: &StatementChange,
        items: &[ConstitutionItem],
    ) -> Result<Option<String>> {
        let StatementChange::Replaced {
            new_text: Some(text),
            statement_id: None,
            changed_on,
            ..
        } = change
        else {
            return Ok(saved_replacement(group, change));
        };
        let Some(open) = self.open_statement_with(text.trim(), items, *changed_on)? else {
            return Ok(None);
        };
        let copies = self.statement_group(&open, items)?.ids();
        let mut saved = group.validities().filter_map(Validity::replaced_by);
        Ok(saved.find(|id| copies.contains(*id)).map(str::to_string))
    }

    /// The Constitution items for the workspace, with what it cannot work out itself.
    pub fn list_constitution_for_review(&mut self) -> Result<Vec<ShownConstitutionItem>> {
        let items = self.list_shown_constitution_items()?;
        let now = Utc::now();
        let counts = self.copies_by_text(&items);
        Ok(items
            .into_iter()
            .map(|item| ShownConstitutionItem {
                has_ended: item.validity.has_ended(now),
                copies: other_copies(&counts, &item.id, &item.claim, &item.validity),
                item,
            })
            .collect())
    }
}

/// The replacement that is saved already, when `change` names no other one.
fn saved_replacement(group: &StatementGroup, change: &StatementChange) -> Option<String> {
    let StatementChange::Replaced {
        new_text,
        statement_id: Some(id),
        ..
    } = change
    else {
        return None;
    };
    let has_new_text = new_text.as_ref().is_some_and(|t| !t.trim().is_empty());
    let is_saved = group
        .validities()
        .any(|validity| validity.replaced_by() == Some(id));
    (is_saved && !has_new_text).then(|| id.clone())
}

fn check_start(new: &StatementGroup, changed_on: Option<DateTime<Utc>>) -> Result<()> {
    let mut ends = new.validities().filter_map(|new| new.valid_until);
    if changed_on.is_some_and(|start| ends.any(|end| end < start)) {
        bail!("The new statement ended before that date");
    }
    Ok(())
}

/// How many other statements a change to this one covers.
pub(super) fn other_copies(
    copies: &CopiesByText,
    id: &str,
    text: &str,
    validity: &Validity,
) -> usize {
    let key = (normalize_key_text(text), end_state(validity));
    let copies = copies.get(&key).into_iter().flatten();
    copies.filter(|other| *other != id).count()
}

fn is_from_setup(item: &ConstitutionItem) -> bool {
    item.source.as_deref() == Some("guided_setup")
}

#[cfg(test)]
mod tests;
