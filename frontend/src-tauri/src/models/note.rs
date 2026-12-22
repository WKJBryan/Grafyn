use chrono::{DateTime, NaiveDate, NaiveDateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;

/// Note status workflow: draft → evidence → canonical
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum NoteStatus {
    #[default]
    Draft,
    Evidence,
    Canonical,
}

impl std::fmt::Display for NoteStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NoteStatus::Draft => write!(f, "draft"),
            NoteStatus::Evidence => write!(f, "evidence"),
            NoteStatus::Canonical => write!(f, "canonical"),
        }
    }
}

impl std::str::FromStr for NoteStatus {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_lowercase().as_str() {
            "draft" => Ok(NoteStatus::Draft),
            "evidence" => Ok(NoteStatus::Evidence),
            "canonical" => Ok(NoteStatus::Canonical),
            _ => Err(format!("Unknown status: {}", s)),
        }
    }
}

/// Full note object with all fields
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Note {
    pub id: String,
    pub title: String,
    pub content: String,
    #[serde(default)]
    pub relative_path: String,
    #[serde(default)]
    pub aliases: Vec<String>,
    pub status: NoteStatus,
    pub tags: Vec<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    #[serde(default)]
    pub schema_version: u32,
    #[serde(default)]
    pub migration_source: Option<String>,
    /// Typed wikilinks with relationship information
    #[serde(default)]
    pub parsed_links: Vec<ParsedLink>,
    /// Additional frontmatter properties
    #[serde(default)]
    pub properties: HashMap<String, serde_json::Value>,
    /// The frontmatter block is not valid YAML; its readable entries still count.
    /// `KnowledgeStore` then changes only the lines of the fields an update edits, and
    /// automatic upkeep leaves the note alone.
    #[serde(skip)]
    pub has_broken_frontmatter: bool,
}

pub const PROP_IS_TOPIC_HUB: &str = "is_topic_hub";
pub const PROP_TOPIC_KEY: &str = "topic_key";
pub const PROP_TOPIC_HUB_IDS: &str = "topic_hub_ids";
pub const PROP_TOPIC_ALIASES: &str = "topic_aliases";
pub const PROP_INFERRED_LINK_IDS: &str = "inferred_link_ids";
pub const PROP_AUTO_INSERTED_LINK_IDS: &str = "auto_inserted_link_ids";
pub const CURRENT_NOTE_SCHEMA_VERSION: u32 = 2;

impl Default for Note {
    fn default() -> Self {
        let now = Utc::now();
        Self {
            id: String::new(),
            title: String::new(),
            content: String::new(),
            relative_path: String::new(),
            aliases: Vec::new(),
            status: NoteStatus::Draft,
            tags: Vec::new(),
            created_at: now,
            updated_at: now,
            schema_version: CURRENT_NOTE_SCHEMA_VERSION,
            migration_source: None,
            parsed_links: Vec::new(),
            properties: HashMap::new(),
            has_broken_frontmatter: false,
        }
    }
}

impl Note {
    /// What to write in `[[ ]]` to link to this note: its title, or its file path when the link
    /// syntax would cut the title short or when another of `notes` has the same title. For notes
    /// made here the path is the id; links do not resolve by the id of any other file.
    pub fn link_target(&self, notes: &[Note]) -> &str {
        let cuts = |text: &str| text.contains(['[', ']', '|', '#']);
        let title = self.title.to_lowercase();
        let shares = |other: &Note| other.id != self.id && other.title.to_lowercase() == title;
        if !cuts(&self.title) && !notes.iter().any(shares) {
            return &self.title;
        }
        let path = &self.relative_path;
        let path = path.strip_suffix(".md").unwrap_or(path);
        if cuts(path) {
            &self.id
        } else {
            path
        }
    }

    pub fn is_topic_hub(&self) -> bool {
        self.properties
            .get(PROP_IS_TOPIC_HUB)
            .and_then(Value::as_bool)
            .unwrap_or(false)
            || self.title.starts_with("Hub: ")
            || self.tags.iter().any(|tag| tag == "hub")
    }

    pub fn topic_key(&self) -> Option<String> {
        self.properties
            .get(PROP_TOPIC_KEY)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(ToOwned::to_owned)
    }

    pub fn topic_hub_ids(&self) -> Vec<String> {
        self.properties
            .get(PROP_TOPIC_HUB_IDS)
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .map(ToOwned::to_owned)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default()
    }

    pub fn topic_aliases(&self) -> Vec<String> {
        self.properties
            .get(PROP_TOPIC_ALIASES)
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .map(ToOwned::to_owned)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default()
    }

    pub fn inferred_link_ids(&self) -> Vec<String> {
        self.properties
            .get(PROP_INFERRED_LINK_IDS)
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .map(ToOwned::to_owned)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default()
    }

    pub fn auto_inserted_link_ids(&self) -> Vec<String> {
        self.properties
            .get(PROP_AUTO_INSERTED_LINK_IDS)
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .map(ToOwned::to_owned)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default()
    }

    pub fn set_topic_hub_metadata(
        &mut self,
        is_topic_hub: bool,
        topic_key: Option<String>,
        topic_hub_ids: Vec<String>,
        topic_aliases: Vec<String>,
    ) {
        set_optional_bool(&mut self.properties, PROP_IS_TOPIC_HUB, is_topic_hub);
        set_optional_string(&mut self.properties, PROP_TOPIC_KEY, topic_key);
        set_optional_string_array(&mut self.properties, PROP_TOPIC_HUB_IDS, topic_hub_ids);
        set_optional_string_array(&mut self.properties, PROP_TOPIC_ALIASES, topic_aliases);
    }
}

fn set_optional_bool(properties: &mut HashMap<String, Value>, key: &str, value: bool) {
    if value {
        properties.insert(key.to_string(), Value::Bool(true));
    } else {
        properties.remove(key);
    }
}

fn set_optional_string(properties: &mut HashMap<String, Value>, key: &str, value: Option<String>) {
    if let Some(value) = value
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
    {
        properties.insert(key.to_string(), Value::String(value));
    } else {
        properties.remove(key);
    }
}

fn set_optional_string_array(
    properties: &mut HashMap<String, Value>,
    key: &str,
    values: Vec<String>,
) {
    let cleaned = values
        .into_iter()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .collect::<Vec<_>>();

    if cleaned.is_empty() {
        properties.remove(key);
    } else {
        properties.insert(
            key.to_string(),
            Value::Array(cleaned.into_iter().map(Value::String).collect()),
        );
    }
}

/// Minimal note metadata for list views
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NoteMeta {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub relative_path: String,
    #[serde(default)]
    pub aliases: Vec<String>,
    pub status: NoteStatus,
    pub tags: Vec<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    #[serde(default)]
    pub schema_version: u32,
    #[serde(default)]
    pub migration_source: Option<String>,
}

impl From<&Note> for NoteMeta {
    fn from(note: &Note) -> Self {
        Self {
            id: note.id.clone(),
            title: note.title.clone(),
            relative_path: note.relative_path.clone(),
            aliases: note.aliases.clone(),
            status: note.status.clone(),
            tags: note.tags.clone(),
            created_at: note.created_at,
            updated_at: note.updated_at,
            schema_version: note.schema_version,
            migration_source: note.migration_source.clone(),
        }
    }
}

/// Request to create a new note
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NoteCreate {
    pub title: String,
    pub content: String,
    #[serde(default)]
    pub relative_path: Option<String>,
    #[serde(default)]
    pub aliases: Vec<String>,
    #[serde(default)]
    pub status: NoteStatus,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default = "default_note_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub migration_source: Option<String>,
    #[serde(default)]
    pub properties: HashMap<String, serde_json::Value>,
}

/// Request to update an existing note
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct NoteUpdate {
    pub title: Option<String>,
    pub content: Option<String>,
    pub relative_path: Option<String>,
    pub aliases: Option<Vec<String>>,
    pub status: Option<NoteStatus>,
    pub tags: Option<Vec<String>>,
    pub schema_version: Option<u32>,
    pub migration_source: Option<String>,
    pub properties: Option<HashMap<String, serde_json::Value>>,
}

/// YAML frontmatter structure
#[derive(Debug, Clone, Default)]
pub struct NoteFrontmatter {
    pub note_id: Option<String>,
    /// Empty when the file has no title: `KnowledgeStore::read_note_file` falls back to
    /// the first H1 heading, then to the humanized filename.
    pub title: String,
    pub aliases: Vec<String>,
    pub status: String,
    pub tags: Vec<String>,
    pub schema_version: u32,
    pub migration_source: Option<String>,
    pub created_at: Option<DateTime<Utc>>,
    pub updated_at: Option<DateTime<Utc>>,
    /// Catch-all for additional frontmatter fields
    pub extra: HashMap<String, serde_json::Value>,
}

impl From<HashMap<String, Value>> for NoteFrontmatter {
    /// Reads every field on its own, so an unreadable value is like a missing one.
    fn from(mut values: HashMap<String, Value>) -> Self {
        let mut take = |key: &str| values.remove(key).unwrap_or_default();
        Self {
            note_id: text(take("note_id")),
            title: text(take("title")).unwrap_or_default(),
            aliases: text_list(take("aliases"), |c| c == ','),
            status: text(take("status")).unwrap_or_default(),
            tags: text_list(take("tags"), |c| c == ',' || c.is_whitespace()),
            schema_version: take("schema_version")
                .as_u64()
                .and_then(|version| version.try_into().ok())
                .unwrap_or_default(),
            migration_source: text(take("migration_source")),
            created_at: date(take("created_at")),
            updated_at: date(take("updated_at")),
            extra: values,
        }
    }
}

/// Text or a whole number as text. A decimal is unreadable: the YAML parser has already
/// turned `2.10` into 2.1.
fn text(value: Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text),
        Value::Number(number) if !number.is_f64() => Some(number.to_string()),
        _ => None,
    }
}

fn text_list(value: Value, is_separator: fn(char) -> bool) -> Vec<String> {
    match value {
        Value::Array(items) => items.into_iter().filter_map(text).collect(),
        Value::String(items) => items.split(is_separator).map(str::to_string).collect(),
        scalar => text(scalar).into_iter().collect(),
    }
}

/// A date without a time or offset is read as UTC.
fn date(value: Value) -> Option<DateTime<Utc>> {
    let text = text(value)?;
    let text = text.trim();
    text.parse::<DateTime<Utc>>().ok().or_else(|| {
        [
            "%Y-%m-%dT%H:%M:%S%.f",
            "%Y-%m-%d %H:%M:%S%.f",
            "%Y-%m-%dT%H:%M",
            "%Y-%m-%d %H:%M",
        ]
        .iter()
        .find_map(|format| NaiveDateTime::parse_from_str(text, format).ok())
        .or_else(|| text.parse::<NaiveDate>().ok()?.and_hms_opt(0, 0, 0))
        .map(|naive| naive.and_utc())
    })
}

/// Search result with score
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchResult {
    pub note: NoteMeta,
    pub score: f32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snippet: Option<String>,
}

/// Response from distilling a note
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DistillResponse {
    #[serde(default)]
    pub created_note_ids: Vec<String>,
    pub message: String,
    #[serde(default)]
    pub skipped_duplicates: usize,
}

/// Semantic relationship type between linked notes
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash, Default)]
#[serde(rename_all = "snake_case")]
pub enum RelationType {
    #[default]
    Related,
    Supports,
    Contradicts,
    Expands,
    Questions,
    Answers,
    Example,
    PartOf,
    /// Bare [[wikilink]] with no type annotation
    Untyped,
}

impl RelationType {
    /// Get the reverse relation for backlinks
    pub fn reverse(&self) -> Self {
        match self {
            RelationType::Supports => RelationType::Related,
            RelationType::Contradicts => RelationType::Contradicts,
            RelationType::Expands => RelationType::Related,
            RelationType::Questions => RelationType::Answers,
            RelationType::Answers => RelationType::Questions,
            RelationType::Example => RelationType::Related,
            RelationType::PartOf => RelationType::Related,
            other => other.clone(),
        }
    }

    /// Parse from string (case-insensitive)
    pub fn from_str_lossy(s: &str) -> Self {
        match s.to_lowercase().replace('-', "_").as_str() {
            "related" => RelationType::Related,
            "supports" => RelationType::Supports,
            "contradicts" => RelationType::Contradicts,
            "expands" => RelationType::Expands,
            "questions" => RelationType::Questions,
            "answers" => RelationType::Answers,
            "example" => RelationType::Example,
            "part_of" | "partof" => RelationType::PartOf,
            _ => RelationType::Untyped,
        }
    }
}

impl std::fmt::Display for RelationType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RelationType::Related => write!(f, "related"),
            RelationType::Supports => write!(f, "supports"),
            RelationType::Contradicts => write!(f, "contradicts"),
            RelationType::Expands => write!(f, "expands"),
            RelationType::Questions => write!(f, "questions"),
            RelationType::Answers => write!(f, "answers"),
            RelationType::Example => write!(f, "example"),
            RelationType::PartOf => write!(f, "part_of"),
            RelationType::Untyped => write!(f, "untyped"),
        }
    }
}

/// A parsed wikilink with optional relationship type
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ParsedLink {
    pub target_title: String,
    #[serde(default)]
    pub target_path: Option<String>,
    pub relation: RelationType,
}

impl ParsedLink {
    /// Lower-cased paths, titles and aliases this link may mean, best match first. The full
    /// title comes before the part ahead of `#`, so a title such as "C# notes" still resolves.
    pub fn lookup_keys(&self) -> Vec<String> {
        let title = self.target_title.to_lowercase();
        let page = title.split('#').next().unwrap_or_default().trim();
        let mut names = vec![title.as_str()];
        if !page.is_empty() && page != title {
            names.push(page);
        }
        let paths = names.iter().map(|name| format!("{name}.md"));
        self.target_path
            .iter()
            .map(|path| path.to_lowercase())
            .chain(names.iter().map(|name| name.to_string()))
            .chain(paths)
            .collect()
    }
}

/// A typed edge in the note graph
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TypedEdge {
    pub target_id: String,
    pub relation: RelationType,
    #[serde(default = "default_graph_edge_provenance")]
    pub provenance: GraphEdgeProvenance,
}

/// Direction of a link (outgoing or backlink)
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum LinkDirection {
    Outgoing,
    Backlink,
}

/// Graph neighbor information with relationship type
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GraphNeighbor {
    pub note: NoteMeta,
    pub direction: LinkDirection,
    pub relation: RelationType,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum GraphNodeKind {
    Note,
    TopicHub,
}

impl std::fmt::Display for GraphNodeKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            GraphNodeKind::Note => write!(f, "note"),
            GraphNodeKind::TopicHub => write!(f, "topic_hub"),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum GraphEdgeKind {
    NoteLink,
    TopicMembership,
    TopicRelated,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum GraphEdgeProvenance {
    #[default]
    Explicit,
    Inferred,
    Topic,
    AutoInserted,
}

impl std::fmt::Display for GraphEdgeProvenance {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            GraphEdgeProvenance::Explicit => write!(f, "explicit"),
            GraphEdgeProvenance::Inferred => write!(f, "inferred"),
            GraphEdgeProvenance::Topic => write!(f, "topic"),
            GraphEdgeProvenance::AutoInserted => write!(f, "auto_inserted"),
        }
    }
}

impl std::fmt::Display for GraphEdgeKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            GraphEdgeKind::NoteLink => write!(f, "note_link"),
            GraphEdgeKind::TopicMembership => write!(f, "topic_membership"),
            GraphEdgeKind::TopicRelated => write!(f, "topic_related"),
        }
    }
}

// ── Chunk-level retrieval types ───────────────────────────────────────────

/// A chunk-level search result: a segment of a note with parent context
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChunkResult {
    pub chunk_id: String,
    pub parent_note_id: String,
    pub parent_title: String,
    pub text: String,
    pub start_char: usize,
    pub end_char: usize,
    pub depth_score: f64,
    pub search_score: f32,
    /// Approximate token count (words * 4/3)
    pub token_estimate: usize,
}

// ── Zettelkasten link discovery types ─────────────────────────────────────

/// A candidate link discovered between notes
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ZettelLinkCandidate {
    pub target_id: String,
    pub target_title: String,
    pub link_type: String,
    pub confidence: f64,
    pub reason: String,
}

fn default_note_schema_version() -> u32 {
    CURRENT_NOTE_SCHEMA_VERSION
}

fn default_graph_edge_provenance() -> GraphEdgeProvenance {
    GraphEdgeProvenance::Explicit
}

/// Request to apply discovered links
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApplyLinksRequest {
    #[serde(default)]
    pub candidates: Vec<ZettelLinkCandidate>,
}

/// Response from applying discovered links
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApplyLinksResponse {
    pub note_id: String,
    pub links_created: usize,
    pub links_attempted: usize,
}
