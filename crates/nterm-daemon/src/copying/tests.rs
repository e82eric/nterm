use super::*;

#[test]
fn a_row_is_revealed_with_rows_around_it_and_no_further() {
    let top = |row, padding| revealed(40, 20, row, padding);
    assert_eq!([43, 56, 42, 57, 10, 90, 0].map(|row| top(row, 3)), [40, 40, 39, 41, 7, 74, 0]);
    assert_eq!([39, 40, 59, 60].map(|row| top(row, 0)), [39, 40, 40, 41]);
    // In a low view there is less around it, and the row is in it.
    for height in 1..8 {
        for row in [0, 9, 10, 11, 50, 99] {
            let top = revealed(10, height, row, 3);
            assert!((top..top + u64::from(height)).contains(&row), "{height}, {row}");
        }
    }
}

#[test]
fn matches_are_marked_only_in_view() {
    let row = |y| CellRange { start: CellPosition { x: 3, y }, end: CellPosition { x: 8, y: y + 1 } };
    let matches: Vec<_> = [40, 29, 22, 19, 18, 4].map(row).into();
    let view = |viewport_top| View { viewport_top, viewport_rows: 10, ..Default::default() };
    assert_eq!(matches_seen(&matches, view(20)), &matches[1..4]);
    assert_eq!(matches_seen(&matches, view(30)), &matches[1..2]);
    assert_eq!(matches_seen(&matches, view(6)), &[]);
    assert_eq!(seen(row(19), false, view(20)), [row(19)]);
    assert_eq!(seen(row(18), false, view(20)), []);
}

#[test]
fn the_bar_picks_the_next_match_from_copy_modes_cursor_and_n_keeps_its_direction() {
    // Newest first, as the search gives them.
    let cell = |x| CellPosition { x, y: 10 };
    let matches: Vec<_> = [14, 8, 2].map(|x| CellRange { start: cell(x), end: cell(x + 1) }).into();
    let result = |error: Option<&str>| SearchResult {
        document_revision: 1,
        query_revision: 3,
        matches: matches.clone(),
        error: error.map(Into::into),
    };
    let bar = |backward| Bar {
        backward,
        text: String::new(),
        regex: false,
        revision: Some(3),
        selected: None,
        error: None,
        opened_top: None,
    };
    for (backward, picked, next) in [(false, 0, 2), (true, 2, 14)] {
        let mut mode = CopyMode::default();
        mode.cursor = cell(8);
        let mut bar = bar(backward);
        bar.take(&mut mode, result(None));
        assert_eq!((bar.selected, bar.revision), (Some(picked), None));
        // Enter lands on it; n goes on in the bar's direction.
        mode.cursor = matches[picked].start;
        assert_eq!(mode.navigate_search(false, 1), Some(cell(next)));
    }
    let (mut mode, mut bar) = (CopyMode::default(), bar(false));
    bar.take(&mut mode, result(Some("invalid regex")));
    assert_eq!((bar.selected, mode.search_matches().len()), (None, 0));
    assert!(bar.error.is_some());
}

#[test]
fn a_resize_captures_every_block_segment_and_restores_exact_text() {
    let mut mode = CopyMode::default();
    let view = View {
        cursor: CellPosition { x: 1, y: 0 },
        total_rows: 3,
        columns: 8,
        viewport_rows: 3,
        viewport_top: 0,
    };
    mode.start(1, view);
    mode.toggle_visual(VisualMode::Blockwise);
    mode.moved(Motion::CharacterJump, CellPosition { x: 3, y: 2 });
    let mut cells = Vec::new();
    let rows = HeldRows::of(8, &["abcdefgh"; 3]);
    let anchors = capture(&mode, &rows, &mut cells).unwrap();
    assert_eq!(anchors.range_count, 3);
    assert_eq!(anchors.text.as_deref(), Some("bcd\nbcd\nbcd"));
    // Cursor/anchor duplicate two of the six row-segment endpoints.
    assert_eq!(cells.len(), 8);
    let narrow = rows.rewrapped(4).ending(0, 6);
    for cell in &mut cells {
        *cell = narrow.carried(&rows, *cell).unwrap();
    }
    let resized = View {
        total_rows: 6,
        columns: 4,
        ..view
    };
    restore(&mut mode, anchors, &cells, resized, &narrow).unwrap();
    assert_eq!(mode.cursor, CellPosition { x: 3, y: 4 });
    assert_eq!(mode.visual_anchor, Some(CellPosition { x: 1, y: 0 }));
    assert_eq!(mode.reflow_selection_text(), Some("bcd\nbcd\nbcd"));
    assert_eq!(mode.reflow_selection_ranges().unwrap().len(), 3);
    let mut next = Vec::new();
    let second = capture(&mode, &narrow, &mut next).unwrap();
    assert_eq!(second.text.as_deref(), Some("bcd\nbcd\nbcd"));
}

#[test]
fn a_resize_block_movement_keeps_rectangle_after_widening() {
    let mut mode = CopyMode::default();
    let view = View {
        cursor: CellPosition { x: 1, y: 0 },
        total_rows: 3,
        columns: 4,
        viewport_rows: 3,
        viewport_top: 0,
    };
    mode.start(1, view);
    mode.toggle_visual(VisualMode::Blockwise);
    mode.moved(Motion::CharacterJump, CellPosition { x: 3, y: 1 });
    let mut cells = Vec::new();
    let rows = HeldRows::of(4, &["abcd"; 3]);
    let anchors = capture(&mode, &rows, &mut cells).unwrap();
    let widened = View { columns: 8, ..view };
    let rows = rows.rewrapped(8).ending(0, 3);
    restore(&mut mode, anchors, &cells, widened, &rows).unwrap();
    let document = Document {
        rows: &rows,
        generation: 1,
        commands: Commands {
            boundaries: &Default::default(),
            patterns: &Arc::new(Patterns::none()),
        },
    };
    assert!(mode.reflow_selection_ranges().is_some());
    for motion in [Motion::Down, Motion::Left] {
        CopyController::new(&mut mode, &document, widened)
            .execute(CopyAction::Motion {
                motion,
                count: 1,
                explicit_count: false,
            })
            .unwrap();
        assert_eq!(mode.visual_mode, VisualMode::Blockwise);
        let selection = mode
            .visual_selection_to(mode.cursor, |row| rows.row(row))
            .unwrap();
        assert!(selection.rectangle);
        assert_eq!(selection.range.start, CellPosition { x: 1, y: 0 });
    }
    assert_eq!(mode.cursor, CellPosition { x: 2, y: 2 });
    assert!(mode.reflow_selection_ranges().is_none());
}

#[test]
fn a_resize_linewise_selection_expands_translated_text_to_full_wrapped_rows() {
    let mut mode = CopyMode::default();
    let view = View {
        cursor: CellPosition { x: 1, y: 0 },
        total_rows: 3,
        columns: 8,
        viewport_rows: 3,
        viewport_top: 0,
    };
    mode.start(1, view);
    mode.toggle_visual(VisualMode::Linewise);
    for columns in [4, 16, 6] {
        // One line of three rows.
        let rows = HeldRows::of(columns as u16, &[&"x".repeat(2 * columns as usize + 3)]);
        // Simulate translated endpoints landing inside a wrapped logical
        // line and at its last text cell instead of the row's right edge.
        let cells = [
            CellPosition { x: 1, y: 1 },
            CellPosition { x: 1, y: 1 },
            CellPosition { x: 0, y: 1 },
            CellPosition { x: 2, y: 2 },
        ];
        restore(
            &mut mode,
            Anchors {
                offset: 0,
                has_anchor: true,
                range_count: 1,
                text: Some("original selected text\n".into()),
            },
            &cells,
            View { columns, ..view },
            &rows,
        )
        .unwrap();
        assert_eq!(
            mode.visual_selection_to(mode.cursor, |row| rows.row(row))
            .unwrap()
            .range,
            CellRange {
                start: CellPosition { x: 0, y: 0 },
                end: CellPosition {
                    x: columns - 1,
                    y: 2
                },
            }
        );
        assert_eq!(
            mode.reflow_selection_text(),
            Some("original selected text\n")
        );
        let mut next = Vec::new();
        capture(&mode, &rows, &mut next).unwrap();
        assert_eq!(next[2], CellPosition { x: 0, y: 0 });
        assert_eq!(
            next[3],
            CellPosition {
                x: columns - 1,
                y: 2
            }
        );
        mode.moved_with_rows(Motion::Down, CellPosition { x: 1, y: 2 }, |row| rows.row(row));
        assert_eq!(mode.visual_mode, VisualMode::Linewise);
        assert_eq!(mode.cursor, CellPosition { x: 1, y: 2 });
        assert_eq!(
            mode.visual_selection_to(mode.cursor, |row| rows.row(row))
            .unwrap()
            .range
            .start,
            CellPosition { x: 0, y: 0 }
        );
    }
}

#[test]
fn a_resize_character_selection_captures_cursor_anchor_and_range() {
    let mut mode = CopyMode::default();
    let view = View {
        cursor: CellPosition { x: 1, y: 0 },
        total_rows: 3,
        columns: 8,
        viewport_rows: 3,
        viewport_top: 0,
    };
    mode.start(1, view);
    mode.toggle_visual(VisualMode::Characterwise);
    mode.moved(Motion::Right, CellPosition { x: 3, y: 0 });
    let mut cells = Vec::new();
    capture(&mode, &HeldRows::of(8, &["abcdefgh"; 3]), &mut cells).unwrap();
    assert_eq!(cells.len(), 4);
    assert_eq!(cells[0], cells[3]);
    assert_eq!(cells[1], cells[2]);
}
