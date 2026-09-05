use eframe::egui;
use lr0_parser_rs::grammar::Symbol;
use lr0_parser_rs::{LrItem, StateInfo};

/// 項集合パネル。状態ごとに LR(0) 項を並べ、完成項には reduce 先読みを添える。
///
/// 先読みは LR(0) では全終端記号、SLR(1) では FOLLOW 集合になる。同じ文法で解析法を
/// 切り替えるとこの差がそのまま見えるので、競合が起きる理由を画面上で読める。
pub(super) fn show_item_sets(
    ui: &mut egui::Ui,
    state_infos: &[StateInfo],
    active_state: Option<usize>,
) {
    if state_infos.is_empty() {
        ui.label(
            egui::RichText::new("No item sets yet. Parse a grammar first.")
                .size(13.0)
                .color(egui::Color32::GRAY),
        );
        return;
    }

    for info in state_infos {
        let is_active = active_state == Some(info.id);
        let mut title = egui::RichText::new(format!("State {}", info.id)).size(14.0);
        if is_active {
            title = title.strong().color(egui::Color32::from_rgb(255, 220, 50));
        }

        egui::CollapsingHeader::new(title)
            .default_open(is_active || info.id == 0)
            .show(ui, |ui| {
                for item in &info.items {
                    ui.label(egui::RichText::new(format_item(item)).monospace().size(13.0));
                }
            });
    }
}

/// `E -> E · + B` 形式。完成項には reduce を書き込む先読み集合を添える。
fn format_item(item: &LrItem) -> String {
    let mut rhs = String::new();
    for (index, symbol) in item.production.right.iter().enumerate() {
        if index == item.dot_pos {
            rhs.push_str("· ");
        }
        rhs.push(symbol_char(symbol));
        rhs.push(' ');
    }
    if item.dot_pos >= item.production.right.len() {
        rhs.push('·');
    }

    let text = format!("{} -> {}", item.production.left.0, rhs.trim_end());

    if item.reduce_lookaheads.is_empty() {
        return text;
    }

    let lookaheads = item
        .reduce_lookaheads
        .iter()
        .map(|terminal| terminal.0.to_string())
        .collect::<Vec<_>>()
        .join(" ");

    format!("{text:<24}{{ {lookaheads} }}")
}

fn symbol_char(symbol: &Symbol) -> char {
    match symbol {
        Symbol::Terminal(terminal) => terminal.0,
        Symbol::NonTerminal(non_terminal) => non_terminal.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lr0_parser_rs::grammar::{NonTerminal, Production, Terminal};

    fn item(left: char, right: &str, dot_pos: usize, lookaheads: &str) -> LrItem {
        LrItem {
            production: Production {
                left: NonTerminal(left),
                right: right
                    .chars()
                    .map(|c| {
                        if c.is_ascii_uppercase() {
                            Symbol::NonTerminal(NonTerminal(c))
                        } else {
                            Symbol::Terminal(Terminal(c))
                        }
                    })
                    .collect(),
            },
            dot_pos,
            reduce_lookaheads: lookaheads.chars().map(Terminal).collect(),
        }
    }

    #[test]
    fn unfinished_item_shows_dot_before_next_symbol_and_no_lookaheads() {
        assert_eq!(format_item(&item('S', "aA", 1, "")), "S -> a · A");
    }

    #[test]
    fn completed_item_shows_trailing_dot_and_lookaheads() {
        let formatted = format_item(&item('S', "a", 1, "$"));

        assert!(formatted.starts_with("S -> a ·"), "{formatted}");
        assert!(formatted.ends_with("{ $ }"), "{formatted}");
    }

    /// 右辺が空の生成規則は常に完成項として扱われる。
    #[test]
    fn epsilon_production_is_rendered_as_completed() {
        let formatted = format_item(&item('A', "", 0, "c"));

        assert!(formatted.starts_with("A -> ·"), "{formatted}");
    }
}
