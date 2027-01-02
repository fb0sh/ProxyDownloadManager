use std::collections::HashSet;

#[derive(Debug, Default, Clone)]
pub struct SelectionState {
    pub selected: HashSet<u64>,
    anchor: Option<u64>,
}

impl SelectionState {
    pub fn contains(&self, id: u64) -> bool {
        self.selected.contains(&id)
    }

    pub fn is_empty(&self) -> bool {
        self.selected.is_empty()
    }

    pub fn toggle(&mut self, id: u64) {
        if !self.selected.remove(&id) {
            self.selected.insert(id);
        }
        self.anchor = Some(id);
    }

    pub fn click_row(&mut self, id: u64, visible_ids: &[u64], shift: bool, ctrl_or_cmd: bool) {
        if shift {
            if let Some(anchor_id) = self.anchor {
                if let (Some(a), Some(b)) = (
                    visible_ids.iter().position(|&x| x == anchor_id),
                    visible_ids.iter().position(|&x| x == id),
                ) {
                    let (lo, hi) = if a < b { (a, b) } else { (b, a) };
                    if !ctrl_or_cmd {
                        self.selected.clear();
                    }
                    for &vid in &visible_ids[lo..=hi] {
                        self.selected.insert(vid);
                    }
                    return;
                }
            }
        }
        if ctrl_or_cmd {
            self.toggle(id);
        } else {
            self.selected.clear();
            self.selected.insert(id);
            self.anchor = Some(id);
        }
    }

    pub fn toggle_select_all(&mut self, visible_ids: &[u64]) {
        if self.all_selected(visible_ids) {
            for id in visible_ids {
                self.selected.remove(id);
            }
        } else {
            for &id in visible_ids {
                self.selected.insert(id);
            }
        }
    }

    pub fn select_all(&mut self, visible_ids: &[u64]) {
        self.selected.clear();
        self.selected.extend(visible_ids.iter().copied());
        self.anchor = visible_ids.first().copied();
    }

    pub fn clear(&mut self) {
        self.selected.clear();
        self.anchor = None;
    }

    pub fn retain_visible(&mut self, visible_ids: &[u64]) {
        if self.selected.is_empty() && self.anchor.is_none() {
            return;
        }
        if self.selected.len() <= 8 {
            self.selected.retain(|id| visible_ids.contains(id));
            if let Some(anchor) = self.anchor {
                if !visible_ids.contains(&anchor) {
                    self.anchor = None;
                }
            }
            return;
        }
        let visible: HashSet<u64> = visible_ids.iter().copied().collect();
        self.selected.retain(|id| visible.contains(id));
        if let Some(anchor) = self.anchor {
            if !visible.contains(&anchor) {
                self.anchor = None;
            }
        }
    }

    pub fn all_selected(&self, visible_ids: &[u64]) -> bool {
        !visible_ids.is_empty()
            && self.selected.len() >= visible_ids.len()
            && visible_ids.iter().all(|id| self.selected.contains(id))
    }

    pub fn any_selected(&self, visible_ids: &[u64]) -> bool {
        !self.selected.is_empty() && visible_ids.iter().any(|id| self.selected.contains(id))
    }

    pub fn remove_ids(&mut self, ids: &[u64]) {
        for id in ids {
            self.selected.remove(id);
            if self.anchor == Some(*id) {
                self.anchor = None;
            }
        }
    }

    pub fn ids_vec(&self) -> Vec<u64> {
        let mut v: Vec<u64> = self.selected.iter().copied().collect();
        v.sort_unstable();
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shift_click_selects_only_visible_filtered_range() {
        let mut sel = SelectionState::default();
        // Filtered subset omits id 2 and 4
        let visible = vec![1, 3, 5, 7];
        sel.click_row(1, &visible, false, false);
        sel.click_row(5, &visible, true, false);
        assert_eq!(sel.ids_vec(), vec![1, 3, 5]);
        assert!(!sel.contains(2));
        assert!(!sel.contains(4));
    }

    #[test]
    fn deleting_anchor_and_selected_items_does_not_panic_on_next_shift_click() {
        let mut sel = SelectionState::default();
        let visible = vec![10, 20, 30];
        sel.click_row(10, &visible, false, false);
        sel.remove_ids(&[10]);
        assert!(sel.is_empty());
        // Shift-click after anchor removal degrades gracefully to single select
        sel.click_row(30, &[20, 30], true, false);
        assert_eq!(sel.ids_vec(), vec![30]);
    }

    #[test]
    fn retain_visible_prunes_hidden_ids_and_stale_anchor() {
        let mut sel = SelectionState::default();
        sel.click_row(1, &[1, 2, 3], false, false);
        sel.click_row(2, &[1, 2, 3], true, false);
        assert_eq!(sel.ids_vec(), vec![1, 2]);

        sel.retain_visible(&[2, 3]);
        assert_eq!(sel.ids_vec(), vec![2]);
        assert!(!sel.contains(1));

        sel.select_all(&[2, 3, 4]);
        assert_eq!(sel.ids_vec(), vec![2, 3, 4]);
        sel.clear();
        assert!(sel.is_empty());
    }

    #[test]
    fn selection_fast_paths_handle_empty_small_and_large_visible_sets() {
        let mut sel = SelectionState::default();
        let visible: Vec<u64> = (1..=50).collect();

        assert!(!sel.any_selected(&visible));
        assert!(!sel.all_selected(&visible));
        sel.retain_visible(&visible);
        assert!(sel.is_empty());

        // Small selection (<= 8) path
        sel.toggle(10);
        sel.toggle(999);
        sel.retain_visible(&visible);
        assert_eq!(sel.ids_vec(), vec![10]);
        assert!(sel.any_selected(&visible));
        assert!(!sel.all_selected(&visible));

        // Large selection (> 8) path
        sel.select_all(&visible);
        assert!(sel.all_selected(&visible));
        assert!(sel.any_selected(&visible));
        sel.retain_visible(&[1, 2, 3]);
        assert_eq!(sel.ids_vec(), vec![1, 2, 3]);
    }
}
