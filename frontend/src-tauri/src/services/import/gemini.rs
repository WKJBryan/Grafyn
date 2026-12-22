//! Parser for Gemini (Google) conversation exports
//!
//! Gemini exports typically have a `project` name, `conversation_id`,
//! and a `messages` array where roles are "user" or "model".

use crate::models::import::*;
use crate::services::import::{messages_id, parse_timestamp};
use serde_json::Value;

/// Check if parsed JSON matches Gemini export format.
pub fn can_parse(data: &Value) -> bool {
    [
        "project",
        "conversation_id",
        "gemini_version",
        "canvas_content",
    ]
    .iter()
    .any(|key| data.get(key).is_some())
        && messages_list(data).is_some()
}

/// Parse Gemini conversations from JSON content.
pub fn parse(data: &Value) -> Vec<ParsedConversation> {
    let conversations: Vec<_> = parse_single(data).into_iter().collect();
    log::info!("Parsed {} Gemini conversations", conversations.len());
    conversations
}

fn parse_single(data: &Value) -> Option<ParsedConversation> {
    let conv_id = data
        .get("conversation_id")
        .or_else(|| data.get("id"))
        .and_then(|v| v.as_str())
        .map(str::to_string);

    let project_name = data
        .get("project")
        .and_then(|v| v.as_str())
        .unwrap_or("Untitled Project");

    let title = format!("Gemini: {}", project_name);

    let messages = extract_messages(messages_list(data)?);

    if messages.is_empty() {
        return None;
    }

    let mut model_info: Vec<String> = Vec::new();
    for msg in &messages {
        if let Some(ref m) = msg.model {
            if !model_info.contains(m) {
                model_info.push(m.clone());
            }
        }
    }
    if model_info.is_empty() {
        model_info.push("gemini".to_string());
    }

    let created_at = parse_timestamp(data.get("export_time").or_else(|| data.get("timestamp")));

    Some(ParsedConversation {
        id: conv_id.unwrap_or_else(|| messages_id("gemini", &messages)),
        title,
        platform: "gemini".to_string(),
        metadata: ConversationMetadata {
            platform: "gemini".to_string(),
            created_at,
            updated_at: created_at,
            message_count: messages.len(),
            model_info,
        },
        messages,
        suggested_tags: vec!["gemini".to_string(), "import".to_string()],
    })
}

fn messages_list(data: &Value) -> Option<&Vec<Value>> {
    ["messages", "chat_messages"]
        .iter()
        .find_map(|key| data.get(key)?.as_array())
}

fn extract_messages(messages_list: &[Value]) -> Vec<ParsedMessage> {
    let mut messages = Vec::new();

    for (i, msg_data) in messages_list.iter().enumerate() {
        let role_str = msg_data.get("role").and_then(|v| v.as_str()).unwrap_or("");

        let role = match role_str {
            "user" => "user",
            "model" => "assistant",
            _ => {
                if i % 2 == 0 {
                    "user"
                } else {
                    "assistant"
                }
            }
        };

        let content = extract_message_content(msg_data);
        if content.is_empty() {
            continue;
        }

        let timestamp = parse_timestamp(msg_data.get("timestamp"));

        let model = if role == "assistant" {
            msg_data
                .get("model")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .or_else(|| Some("gemini".to_string()))
        } else {
            None
        };

        messages.push(ParsedMessage {
            index: i,
            role: role.to_string(),
            content,
            timestamp,
            model,
        });
    }

    messages
}

fn extract_message_content(msg_data: &Value) -> String {
    let Some(content_obj) = msg_data.get("content") else {
        return String::new();
    };

    // Simple string
    if let Some(s) = content_obj.as_str() {
        return s.to_string();
    }

    // Object with parts (multimodal content)
    if let Some(parts) = content_obj.get("parts").and_then(|v| v.as_array()) {
        let text_parts: Vec<String> = parts
            .iter()
            .filter_map(|part| {
                if let Some(s) = part.as_str() {
                    return Some(s.to_string());
                }
                if let Some(text) = part.get("text").and_then(|v| v.as_str()) {
                    return Some(text.to_string());
                }
                if let Some(code) = part.get("code").and_then(|v| v.as_str()) {
                    let lang = part.get("language").and_then(|v| v.as_str()).unwrap_or("");
                    return Some(format!("```{}\n{}\n```", lang, code));
                }
                None
            })
            .collect();
        return text_parts.join("\n");
    }

    String::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn json(content: &str) -> Value {
        serde_json::from_str(content).unwrap()
    }

    #[test]
    fn test_can_parse_gemini() {
        let content = r#"{"project": "Test", "messages": [{"role": "user", "content": "hi"}]}"#;
        assert!(can_parse(&json(content)));
    }

    #[test]
    fn test_parse_gemini_conversation() {
        let content = r#"{
            "project": "My Project",
            "conversation_id": "gem1",
            "messages": [
                {"role": "user", "content": "What is Rust?"},
                {"role": "model", "content": "Rust is a systems programming language.", "model": "gemini-pro"}
            ]
        }"#;

        let result = parse(&json(content));
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].title, "Gemini: My Project");
        assert_eq!(result[0].messages.len(), 2);
        assert_eq!(result[0].messages[0].role, "user");
        assert_eq!(result[0].messages[1].role, "assistant");
        assert_eq!(result[0].messages[1].model, Some("gemini-pro".to_string()));
    }
}
