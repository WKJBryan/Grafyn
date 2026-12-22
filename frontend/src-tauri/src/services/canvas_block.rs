//! The marked part of a note that "Save as Note" on a canvas writes. Text outside the
//! markers belongs to the user.

const START: &str = "<!-- GRAFYN:CANVAS:START -->";
const END: &str = "<!-- GRAFYN:CANVAS:END -->";

/// `text` between the markers, with the line breaks a note is read back with. Marker text
/// inside it is escaped, so it cannot end the block.
pub fn wrap(text: &str) -> String {
    let text = text
        .replace("\r\n", "\n")
        .replace("<!-- GRAFYN:CANVAS:", "&lt;!-- GRAFYN:CANVAS:");
    format!("{START}\n{}\n{END}", text.trim_end())
}

/// `content` with its block replaced by `block`, or `block` added at the end when no
/// marker pair is left.
pub fn replace(content: &str, block: &str) -> String {
    // The last start marker, so text the user wrote after a damaged block is never inside.
    let range = content.rfind(START).and_then(|start| {
        let length = content[start..].find(END)? + END.len();
        Some(start..start + length)
    });
    match range {
        Some(range) => format!(
            "{}{block}{}",
            &content[..range.start],
            &content[range.end..]
        ),
        None => format!("{content}\n\n{block}\n"),
    }
}

/// `content` for search, distilling and prompts, where the markers are noise.
pub fn without_markers(content: &str) -> String {
    content.replace(START, "").replace(END, "")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_text_between_the_markers_is_replaced() {
        let note = format!("  mine \n\n{}\nafter\n\n", wrap("old"));

        let updated = replace(&note, &wrap("new"));

        assert_eq!(
            updated,
            format!("  mine \n\n{START}\nnew\n{END}\nafter\n\n")
        );
        assert_eq!(replace(&updated, &wrap("new")), updated);
    }

    #[test]
    fn a_damaged_pair_gets_a_new_block_and_later_saves_replace_only_that_one() {
        for damaged in [
            "mine".to_string(),
            format!("{START}\nold\nmine"),
            format!("old\n{END}\nmine"),
            format!("{END}\nmine\n{START}\nold"),
        ] {
            let updated = replace(&damaged, &wrap("one"));
            assert_eq!(updated, format!("{damaged}\n\n{}\n", wrap("one")));

            let again = replace(&updated, &wrap("two"));
            assert_eq!(again, format!("{damaged}\n\n{}\n", wrap("two")));
        }
    }

    #[test]
    fn marker_text_in_an_answer_stays_inside_the_block() {
        let block = wrap(&format!("a {END} b {START} c"));
        let note = format!("{block}\nmine");

        assert_eq!(
            replace(&note, &wrap("new")),
            format!("{}\nmine", wrap("new"))
        );
        assert!(!without_markers(&note).contains("<!--"));
    }
}
