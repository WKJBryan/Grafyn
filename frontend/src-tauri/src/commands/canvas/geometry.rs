//! Place new responses around existing cards without moving authored positions.
use crate::models::canvas::{CanvasSession, TilePosition};

pub(super) fn occupied_positions(session: &CanvasSession) -> Vec<TilePosition> {
    session
        .prompt_tiles
        .iter()
        .flat_map(|tile| {
            std::iter::once(tile.position.clone()).chain(
                tile.responses
                    .values()
                    .map(|response| response.position.clone()),
            )
        })
        .chain(session.debates.iter().map(|debate| debate.position.clone()))
        .collect()
}

pub(super) fn find_free_position(
    mut candidate: TilePosition,
    occupied: &[TilePosition],
) -> TilePosition {
    const GAP: f64 = 40.0;
    loop {
        let next_y = occupied
            .iter()
            .filter(|rect| {
                candidate.x < rect.x + rect.width + GAP
                    && candidate.x + candidate.width + GAP > rect.x
                    && candidate.y < rect.y + rect.height + GAP
                    && candidate.y + candidate.height + GAP > rect.y
            })
            .map(|rect| rect.y + rect.height + GAP)
            .reduce(f64::max);
        match next_y {
            Some(y) => candidate.y = y,
            None => return candidate,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f64, y: f64) -> TilePosition {
        TilePosition {
            x,
            y,
            width: 280.0,
            height: 200.0,
        }
    }

    #[test]
    fn skips_all_colliding_cards_and_leaves_existing_positions_alone() {
        let occupied = vec![rect(0.0, 0.0), rect(0.0, 220.0), rect(900.0, 40.0)];
        let placed = find_free_position(rect(0.0, 0.0), &occupied);
        assert_eq!(placed.y, 460.0);
        assert_eq!(placed.x, 0.0);
        assert_eq!(occupied[0].y, 0.0);
        assert_eq!(occupied[1].y, 220.0);
        assert_eq!(occupied[2].y, 40.0);
    }

    #[test]
    fn preserves_free_candidates_and_reserves_each_new_response() {
        let mut occupied = vec![rect(900.0, 0.0)];
        let first = find_free_position(rect(0.0, 0.0), &occupied);
        assert_eq!(first.y, 0.0);
        occupied.push(first);
        let second = find_free_position(rect(0.0, 0.0), &occupied);
        assert_eq!(second.y, 240.0);
    }
}
