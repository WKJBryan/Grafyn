//! Vault performance benchmark. Ignored by default; run with
//! `BENCH_N=5000 cargo test --release --no-default-features --features mcp --bin grafyn-mcp vault_perf -- --ignored --nocapture`
//! and compare the `BENCH` lines before and after an engine change.
//!
//! Notes are synthetic (6 paragraphs, 3 wikilinks, 2 tags each), so absolute
//! numbers differ from real vaults; the growth with vault size is what matters.

use crate::models::note::{NoteCreate, NoteStatus, NoteUpdate};
use crate::services::{
    chunk_index::ChunkIndex, graph_index::GraphIndex, knowledge_store::KnowledgeStore,
    link_discovery::LinkDiscoveryService, search::SearchService, topic_hub,
};
use std::time::Instant;

const WORDS: [&str; 20] = [
    "alpha", "beta", "gamma", "delta", "rust", "graph", "memory", "twin", "decision", "search",
    "canvas", "model", "value", "family", "career", "health", "money", "design", "agent", "vault",
];

fn ms(start: Instant) -> f64 {
    start.elapsed().as_secs_f64() * 1000.0
}

fn synthetic_note(index: usize, total: usize) -> NoteCreate {
    let mut body = String::new();
    for paragraph in 0..6 {
        for word in 0..60 {
            body.push_str(WORDS[(index * 7 + paragraph * 13 + word * 31) % WORDS.len()]);
            body.push(' ');
        }
        body.push_str("\n\n");
    }
    for k in 1..4 {
        body.push_str(&format!("- [[Note {}]]\n", (index * k * 17 + 3) % total));
    }
    NoteCreate {
        title: format!("Note {}", index),
        content: body,
        relative_path: None,
        aliases: Vec::new(),
        status: NoteStatus::default(),
        tags: vec![
            WORDS[index % 20].to_string(),
            WORDS[(index / 3) % 20].to_string(),
        ],
        schema_version: crate::models::note::CURRENT_NOTE_SCHEMA_VERSION,
        migration_source: None,
        optimizer_managed: false,
        properties: Default::default(),
    }
}

#[test]
#[ignore]
fn vault_perf() {
    let n: usize = std::env::var("BENCH_N")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(2000);
    let vault = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let mut store = KnowledgeStore::new(vault.path().to_path_buf(), data.path().to_path_buf());

    let start = Instant::now();
    for index in 0..n {
        store.create_note(synthetic_note(index, n)).unwrap();
    }
    println!("BENCH n={} import_all_ms={:.0}", n, ms(start));

    let start = Instant::now();
    let _cold = KnowledgeStore::new(vault.path().to_path_buf(), data.path().to_path_buf());
    println!("BENCH cold_load_ms={:.1}", ms(start));

    let start = Instant::now();
    topic_hub::sync_topic_hubs(&mut store).unwrap();
    println!("BENCH hub_sync_first_ms={:.0}", ms(start));
    let start = Instant::now();
    let notes = topic_hub::sync_topic_hubs(&mut store).unwrap().all_notes;
    println!("BENCH hub_sync_steady_ms={:.1}", ms(start));

    let mut graph = GraphIndex::new();
    graph.build_from_notes(&notes);
    let mut search = SearchService::new(data.path().join("search")).unwrap();
    search.reindex_all(&notes).unwrap();
    let mut chunks = ChunkIndex::new(data.path().join("chunks")).unwrap();
    chunks.reindex_all(&notes).unwrap();
    let mut discovery = LinkDiscoveryService::new(data.path().join("discovery"));
    discovery.bootstrap(&notes);

    let start = Instant::now();
    for _ in 0..100 {
        search.search("family career decision", 20).unwrap();
    }
    println!("BENCH search_query_avg_ms={:.2}", ms(start) / 100.0);

    // The editor's save path (`commit_note_write_deferred`): one edited note that
    // gains a new link, indexed everywhere except the deferred topic-hub sync.
    let saves = 20;
    let start = Instant::now();
    for (save, note) in notes.iter().take(saves).enumerate() {
        let id = note.id.clone();
        let updated = store
            .update_note(
                &id,
                NoteUpdate {
                    content: Some(format!(
                        "Edited {} with a link to [[Note {}]].",
                        save,
                        save + 1
                    )),
                    ..Default::default()
                },
            )
            .unwrap();
        crate::services::index_commit::index_note_for_search(&mut search, &updated).unwrap();
        crate::services::index_commit::commit_search(&mut search).unwrap();
        chunks.index_note_chunks(&updated).unwrap();
        chunks.commit().unwrap();
        graph.update_note(&updated);
        discovery.sync_note(&updated);
    }
    println!("BENCH save_path_avg_ms={:.1}", ms(start) / saves as f64);
}
