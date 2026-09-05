use std::collections::{BTreeMap, BTreeSet};

use crate::follow::follow_sets;
use crate::grammar::{EOF, Grammar, NonTerminal, Production, Symbol, Terminal};

/// 非終端記号 -> その左辺を持つ完成項が reduce を書き込む先読み集合。
///
/// LR(0) と SLR(1) の差はこのマップの中身だけであり、項集合の構築と表の走査は共通である。
type ReduceLookaheads = BTreeMap<NonTerminal, BTreeSet<Terminal>>;

type ActionTable = BTreeMap<(InternalState, Terminal), Action>;
type GotoTable = BTreeMap<(InternalState, NonTerminal), InternalState>;
type Edges = BTreeMap<(InternalState, Symbol), InternalState>;

/// 解析法。LR(0) と SLR(1) の差は `ReduceLookaheads` の作り方だけである。
#[derive(Clone, Copy)]
enum Strategy {
    Lr0,
    Slr,
}

pub fn compile_lr0(grammar: &Grammar) -> Result<CompiledParser, ParserError> {
    compile_with(grammar, Strategy::Lr0)
}

pub fn compile_slr(grammar: &Grammar) -> Result<CompiledParser, ParserError> {
    compile_with(grammar, Strategy::Slr)
}

fn compile_with(grammar: &Grammar, strategy: Strategy) -> Result<CompiledParser, ParserError> {
    let (productions, augmented_start) = augment(grammar)?;

    let non_terminals = grammar.non_terminals();
    let terminals = grammar.terminals();

    let (item_sets, edges) = build_item_sets(&productions, &non_terminals, &terminals);
    let reduce_lookaheads = match strategy {
        Strategy::Lr0 => all_terminals_lookaheads(&productions, &terminals),
        Strategy::Slr => follow_sets(&productions, augmented_start),
    };
    let (action_table, goto_table) =
        build_tables(&productions, &item_sets, &edges, &reduce_lookaheads)?;
    let state_infos =
        build_state_infos(&item_sets, &edges, &reduce_lookaheads, augmented_start);

    Ok(CompiledParser {
        state_count: item_sets.len(),
        productions,
        action_table,
        goto_table,
        start_state: 0,
        state_infos,
    })
}

/// LR(0) 項集合の正準集合と遷移辺を構築する。SLR(1) もこの結果をそのまま使う。
fn build_item_sets(
    productions: &[Production],
    non_terminals: &BTreeSet<NonTerminal>,
    terminals: &BTreeSet<Terminal>,
) -> (Vec<BTreeSet<Item>>, Edges) {
    let initial_item = Item {
        production: productions[0].clone(),
        dot_pos: 0,
    };
    let mut item_sets = vec![closure(
        &vec![initial_item].into_iter().collect(),
        productions,
        non_terminals,
    )];
    let mut edges = Edges::new();

    let mut all_symbols: Vec<Symbol> = Vec::new();
    all_symbols.extend(terminals.iter().copied().map(Symbol::Terminal));
    all_symbols.extend(non_terminals.iter().copied().map(Symbol::NonTerminal));

    let mut state_id = 0;
    while state_id < item_sets.len() {
        let current_set = item_sets[state_id].clone();

        for symbol in &all_symbols {
            let goto_set = goto(&current_set, symbol.clone(), productions, non_terminals);
            if goto_set.is_empty() {
                continue;
            }

            let next_state = match item_sets.iter().position(|set| *set == goto_set) {
                Some(existing) => existing,
                None => {
                    item_sets.push(goto_set);
                    item_sets.len() - 1
                }
            };

            edges.insert((state_id, symbol.clone()), next_state);
        }

        state_id += 1;
    }

    (item_sets, edges)
}

/// LR(0) の reduce 先読み: どの完成項も全終端記号と `$` に対して reduce を書く。
fn all_terminals_lookaheads(
    productions: &[Production],
    terminals: &BTreeSet<Terminal>,
) -> ReduceLookaheads {
    let mut every = terminals.clone();
    every.insert(EOF);

    productions
        .iter()
        .map(|production| (production.left, every.clone()))
        .collect()
}

fn build_tables(
    productions: &[Production],
    item_sets: &[BTreeSet<Item>],
    edges: &Edges,
    reduce_lookaheads: &ReduceLookaheads,
) -> Result<(ActionTable, GotoTable), ParserError> {
    let mut action_table = ActionTable::new();
    let mut goto_table = GotoTable::new();

    for (state_id, item_set) in item_sets.iter().enumerate() {
        for item in item_set {
            if item.dot_pos < item.production.right.len() {
                let next_symbol = item.production.right[item.dot_pos].clone();
                let Some(&next_state) = edges.get(&(state_id, next_symbol.clone())) else {
                    continue;
                };

                match next_symbol {
                    Symbol::Terminal(terminal) => {
                        insert_action(
                            &mut action_table,
                            state_id,
                            terminal,
                            Action::Shift(next_state),
                        )?;
                    }
                    Symbol::NonTerminal(non_terminal) => {
                        goto_table.insert((state_id, non_terminal), next_state);
                    }
                }
            } else {
                let production_id = productions
                    .iter()
                    .position(|production| *production == item.production)
                    .ok_or(ParserError::MissingProduction)?;

                if production_id == 0 {
                    insert_action(&mut action_table, state_id, EOF, Action::Accept)?;
                } else {
                    let lookaheads = reduce_lookaheads
                        .get(&item.production.left)
                        .into_iter()
                        .flatten();
                    for &terminal in lookaheads {
                        insert_action(
                            &mut action_table,
                            state_id,
                            terminal,
                            Action::Reduce(production_id),
                        )?;
                    }
                }
            }
        }
    }

    Ok((action_table, goto_table))
}

/// 完成項が reduce を書き込む先読み集合。未完成項では空。
///
/// 拡張生成規則 S' -> S の完成項だけは reduce ではなく Accept を書くので、
/// `build_tables` と同じく `$` だけを返す。
fn item_reduce_lookaheads(
    item: &Item,
    reduce_lookaheads: &ReduceLookaheads,
    augmented_start: NonTerminal,
) -> BTreeSet<Terminal> {
    if item.dot_pos < item.production.right.len() {
        return BTreeSet::new();
    }
    if item.production.left == augmented_start {
        return [EOF].into_iter().collect();
    }
    reduce_lookaheads
        .get(&item.production.left)
        .cloned()
        .unwrap_or_default()
}

fn build_state_infos(
    item_sets: &[BTreeSet<Item>],
    edges: &Edges,
    reduce_lookaheads: &ReduceLookaheads,
    augmented_start: NonTerminal,
) -> Vec<StateInfo> {
    item_sets
        .iter()
        .enumerate()
        .map(|(id, item_set)| {
            let items = item_set
                .iter()
                .map(|item| LrItem {
                    production: item.production.clone(),
                    dot_pos: item.dot_pos,
                    reduce_lookaheads: item_reduce_lookaheads(
                        item,
                        reduce_lookaheads,
                        augmented_start,
                    ),
                })
                .collect();
            let mut transitions: Vec<(Symbol, usize)> = edges
                .iter()
                .filter(|((state, _), _)| *state == id)
                .map(|((_, sym), &next)| (sym.clone(), next))
                .collect();
            transitions.sort_by(|a, b| a.0.cmp(&b.0));
            StateInfo {
                id,
                items,
                transitions,
            }
        })
        .collect()
}

/// 拡張生成規則 S' -> S を先頭に挿入する。
///
/// S' には文法中で未使用の大文字を選ぶ。既存の非終端記号と衝突すると拡張生成規則が
/// 実在の生成規則と値として等しくなり、production id 0 の判定が Accept を誤って
/// 書き込む。非終端記号は単一大文字に限られるため、26 文字すべて使用済みなら失敗する。
fn augment(grammar: &Grammar) -> Result<(Vec<Production>, NonTerminal), ParserError> {
    let used = grammar.non_terminals();
    let augmented_start = ('A'..='Z')
        .map(NonTerminal)
        .find(|candidate| !used.contains(candidate))
        .ok_or(ParserError::NoAvailableStartSymbol)?;

    let mut productions = grammar.productions.clone();
    productions.insert(
        0,
        Production {
            left: augmented_start,
            right: vec![Symbol::NonTerminal(grammar.start)],
        },
    );

    Ok((productions, augmented_start))
}

fn insert_action(
    table: &mut ActionTable,
    state: InternalState,
    terminal: Terminal,
    action: Action,
) -> Result<(), ParserError> {
    match table.entry((state, terminal)) {
        std::collections::btree_map::Entry::Vacant(entry) => {
            entry.insert(action);
        }
        std::collections::btree_map::Entry::Occupied(entry) => {
            if *entry.get() != action {
                return Err(ParserError::Conflict(Conflict {
                    state,
                    terminal,
                    existing: *entry.get(),
                    incoming: action,
                }));
            }
        }
    }
    Ok(())
}

fn closure(
    items: &BTreeSet<Item>,
    productions: &[Production],
    non_terminals: &BTreeSet<NonTerminal>,
) -> BTreeSet<Item> {
    let mut closure_set = items.clone();
    let mut new_items_to_add = closure_set.clone();

    loop {
        let mut added_this_round = false;
        let current_items = new_items_to_add.clone();
        new_items_to_add.clear();

        for item in &current_items {
            if item.dot_pos >= item.production.right.len() {
                continue;
            }

            let next_symbol = item.production.right[item.dot_pos].clone();
            let Symbol::NonTerminal(non_terminal) = next_symbol else {
                continue;
            };

            if !non_terminals.contains(&non_terminal) {
                continue;
            }

            for production in productions
                .iter()
                .filter(|production| production.left == non_terminal)
            {
                let next_item = Item {
                    production: production.clone(),
                    dot_pos: 0,
                };

                if closure_set.insert(next_item.clone()) {
                    new_items_to_add.insert(next_item);
                    added_this_round = true;
                }
            }
        }

        if !added_this_round {
            break;
        }
    }

    closure_set
}

fn goto(
    items: &BTreeSet<Item>,
    symbol: Symbol,
    productions: &[Production],
    non_terminals: &BTreeSet<NonTerminal>,
) -> BTreeSet<Item> {
    let mut next_items = BTreeSet::new();

    for item in items {
        if item.dot_pos < item.production.right.len()
            && item.production.right[item.dot_pos] == symbol
        {
            let mut next_item = item.clone();
            next_item.dot_pos += 1;
            next_items.insert(next_item);
        }
    }

    closure(&next_items, productions, non_terminals)
}

#[derive(PartialEq, Eq, Hash, Clone, Debug, PartialOrd, Ord)]
struct Item {
    production: Production,
    dot_pos: usize,
}

pub type InternalState = usize;
type ProductionId = usize;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct LrItem {
    pub production: Production,
    pub dot_pos: usize,
    /// この**完成項**が reduce を書き込む先読み集合。未完成項では常に空。
    ///
    /// LR(0) では全終端記号、SLR(1) では FOLLOW 集合になるので、同じ項集合を
    /// 見比べれば競合の理由が読める。
    ///
    /// これは LR(1) / LALR(1) の先読みとは**別概念**である。LR(1) の先読みは項の
    /// 同一性を決める要素で未完成項にも付き、状態分裂の原因そのものになる。
    /// 両者を一つのフィールドに統合できるかは LR(1) を実装してから判断する。
    pub reduce_lookaheads: BTreeSet<Terminal>,
}

#[derive(Debug, Clone)]
pub struct StateInfo {
    pub id: usize,
    pub items: Vec<LrItem>,
    pub transitions: Vec<(Symbol, usize)>,
}

pub struct CompiledParser {
    productions: Vec<Production>,
    action_table: ActionTable,
    goto_table: GotoTable,
    start_state: InternalState,
    state_count: usize,
    state_infos: Vec<StateInfo>,
}

impl CompiledParser {
    pub fn start_state(&self) -> InternalState {
        self.start_state
    }

    pub fn action(&self, state: InternalState, terminal: Terminal) -> Option<Action> {
        self.action_table.get(&(state, terminal)).copied()
    }

    pub fn goto(
        &self,
        state: InternalState,
        non_terminal: NonTerminal,
    ) -> Option<InternalState> {
        self.goto_table.get(&(state, non_terminal)).copied()
    }

    pub fn production(&self, id: ProductionId) -> Option<&Production> {
        self.productions.get(id)
    }

    pub fn state_count(&self) -> usize {
        self.state_count
    }

    pub fn state_infos(&self) -> &[StateInfo] {
        &self.state_infos
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Shift(InternalState),
    Reduce(ProductionId),
    Accept,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParserError {
    Conflict(Conflict),
    MissingProduction,
    /// 大文字 26 文字がすべて非終端記号として使われており、拡張開始記号を作れない。
    NoAvailableStartSymbol,
}

/// 同じ (状態, 先読み) セルを 2 つの action が奪い合っている状態。
///
/// `existing` と `incoming` の順序は表の構築順に由来する実装詳細なので、
/// 表示は順序に依存しない形にすること。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conflict {
    pub state: InternalState,
    pub terminal: Terminal,
    pub existing: Action,
    pub incoming: Action,
}

impl Conflict {
    /// "Shift/Reduce" のような種別ラベル。2 つの action の順序には依存しない。
    pub fn kind(&self) -> &'static str {
        match (self.existing, self.incoming) {
            (Action::Shift(_), Action::Reduce(_)) | (Action::Reduce(_), Action::Shift(_)) => {
                "Shift/Reduce"
            }
            (Action::Reduce(_), Action::Reduce(_)) => "Reduce/Reduce",
            _ => "Conflict",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::AstNode;
    use crate::grammar::{parse_grammar_text, parse_input_text};
    use crate::runtime::run;

    #[test]
    fn compile_builds_start_state() {
        let grammar = parse_grammar_text("E -> E+B\nE -> B\nB -> 0\nB -> 1").unwrap();
        let machine = compile_lr0(&grammar).unwrap();

        assert_eq!(machine.start_state(), 0);
    }

    /// 開始記号 E の隣の文字 F が実在する非終端記号のため、拡張生成規則 F -> E が
    /// 文法内の F -> E と値として等しくなり、production id 0 = Accept と誤認される。
    #[test]
    fn augmented_start_does_not_collide_with_existing_non_terminal() {
        let grammar = parse_grammar_text("E -> aF\nF -> E\nE -> b").unwrap();
        let machine = compile_lr0(&grammar).unwrap();
        let input = parse_input_text("ab").unwrap();

        let result = run(&machine, &input).unwrap();

        assert_eq!(
            result.ast,
            AstNode::NonTerminal(
                'E',
                vec![
                    AstNode::Terminal('a'),
                    AstNode::NonTerminal(
                        'F',
                        vec![AstNode::NonTerminal('E', vec![AstNode::Terminal('b')])],
                    ),
                ],
            )
        );
    }

    /// `a` を読んだ状態は { S -> a·A, S -> a·, A -> ·b }。
    /// LR(0) は完成項の reduce を全終端記号に書くため `b` で Shift と衝突するが、
    /// SLR は FOLLOW(S) = {$} に絞るので競合しない。
    const SLR_ONLY: &str = "S -> aA\nS -> a\nA -> b";

    #[test]
    fn lr0_conflicts_on_grammar_that_slr_accepts() {
        let grammar = parse_grammar_text(SLR_ONLY).unwrap();

        assert!(matches!(
            compile_lr0(&grammar),
            Err(ParserError::Conflict(_))
        ));
        assert!(compile_slr(&grammar).is_ok());
    }

    #[test]
    fn lr0_conflict_reports_terminal_and_competing_actions() {
        let grammar = parse_grammar_text(SLR_ONLY).unwrap();
        let Err(ParserError::Conflict(conflict)) = compile_lr0(&grammar) else {
            panic!("expected a Shift/Reduce conflict");
        };

        // 状態番号は項集合の生成順に依存するのでアサートしない。
        assert_eq!(conflict.terminal, Terminal('b'));
        assert_eq!(conflict.kind(), "Shift/Reduce");
    }

    #[test]
    fn slr_parses_grammar_rejected_by_lr0() {
        let grammar = parse_grammar_text(SLR_ONLY).unwrap();
        let machine = compile_slr(&grammar).unwrap();

        let long = run(&machine, &parse_input_text("ab").unwrap()).unwrap();
        assert_eq!(
            long.ast,
            AstNode::NonTerminal(
                'S',
                vec![
                    AstNode::Terminal('a'),
                    AstNode::NonTerminal('A', vec![AstNode::Terminal('b')]),
                ],
            )
        );

        let short = run(&machine, &parse_input_text("a").unwrap()).unwrap();
        assert_eq!(
            short.ast,
            AstNode::NonTerminal('S', vec![AstNode::Terminal('a')])
        );
    }

    /// FOLLOW(E) = {'<', '>', $} が終端記号全体と一致するため、SLR の reduce 集合は
    /// LR(0) と同じになり競合が残る。SLR は万能ではない。
    #[test]
    fn paren_grammar_conflicts_under_both_lr0_and_slr() {
        let grammar = parse_grammar_text(include_str!("../paren_reducer")).unwrap();

        assert!(matches!(
            compile_lr0(&grammar),
            Err(ParserError::Conflict(_))
        ));
        assert!(matches!(
            compile_slr(&grammar),
            Err(ParserError::Conflict(_))
        ));
    }

    fn completed_item_lookaheads(
        machine: &CompiledParser,
        left: char,
        right_len: usize,
    ) -> BTreeSet<Terminal> {
        machine
            .state_infos()
            .iter()
            .flat_map(|info| info.items.iter())
            .find(|item| {
                item.production.left == NonTerminal(left)
                    && item.production.right.len() == right_len
                    && item.dot_pos == right_len
            })
            .map(|item| item.reduce_lookaheads.clone())
            .expect("completed item not found")
    }

    /// 同じ完成項の先読みが、LR(0) の全終端記号から SLR の FOLLOW へ絞られる。
    /// これが画面上で 2 つの解析法を見比べられる根拠になる。
    #[test]
    fn reduce_lookaheads_narrow_from_all_terminals_to_follow() {
        let grammar = parse_grammar_text(include_str!("../reducer")).unwrap();

        let by_lr0 = completed_item_lookaheads(&compile_lr0(&grammar).unwrap(), 'B', 1);
        let by_slr = completed_item_lookaheads(&compile_slr(&grammar).unwrap(), 'B', 1);

        assert_eq!(by_lr0, "*+01$".chars().map(Terminal).collect());
        assert_eq!(by_slr, "*+$".chars().map(Terminal).collect());
    }

    #[test]
    fn unfinished_items_carry_no_reduce_lookaheads() {
        let grammar = parse_grammar_text(include_str!("../reducer")).unwrap();
        let machine = compile_slr(&grammar).unwrap();

        for item in machine.state_infos().iter().flat_map(|info| info.items.iter()) {
            if item.dot_pos < item.production.right.len() {
                assert!(
                    item.reduce_lookaheads.is_empty(),
                    "unfinished item carried lookaheads: {item:?}"
                );
            }
        }
    }

    #[test]
    fn lr0_and_slr_agree_on_arithmetic_grammar() {
        let grammar = parse_grammar_text(include_str!("../reducer")).unwrap();
        let input = parse_input_text("1+1*1").unwrap();

        let by_lr0 = run(&compile_lr0(&grammar).unwrap(), &input).unwrap();
        let by_slr = run(&compile_slr(&grammar).unwrap(), &input).unwrap();

        assert_eq!(by_lr0.ast, by_slr.ast);
    }
}
