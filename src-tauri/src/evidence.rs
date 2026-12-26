//! 보내도 된다고 확인한 발췌와 보드의 글, 지난 작업에서 이번에 보낼 것을 고르고, AI가 근거로 든 번호를 확인한다.
//! 대화와 만들기가 함께 쓴다. 이 컴퓨터 안에서만 고르며 AI를 부르지 않는다.

use crate::past::{fold, topic_terms};
use crate::read::Who;
use crate::store::{Material, SentPiece};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::cmp::Reverse;
use std::mem;

/// 대화에서 보낼 보드의 양. JSON의 글자 수이며, 넘을 때만 글을 덜어 낸다.
const BOARD_CHARS: usize = 1600;
/// 그룹의 이름만으로 양이 거의 차도 글에 남겨 두는 몫.
const BOARD_NOTES_LEAST: usize = 800;
/// 이미 질문을 받은 지난 작업마다 보낼 말의 개수.
const PAST_LINES: usize = 2;

/// 보낼 글 하나. 이름과 위치와 글이 사람이 확인한 그대로다.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Passage {
    /// 자료의 번호. 만들기에서 보내는 보드의 글처럼 자료가 아니면 비어 있다.
    pub source: String,
    pub name: String,
    pub place: String,
    pub text: String,
    /// 가져온 대화에서 온 글이면 말한 쪽.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub who: Option<Who>,
}

/// 한 번에 보내는 양.
pub struct Budget {
    pub chars: usize,
    pub pieces: usize,
}

impl Budget {
    pub fn holds(&self, passages: &[Passage]) -> bool {
        passages.len() <= self.pieces && passages.iter().map(size).sum::<usize>() <= self.chars
    }
}

/// 이번에 보낼 발췌. 차례가 곧 AI에 알려 주는 번호(1부터)다.
pub struct Chosen {
    passages: Vec<Passage>,
    /// 확인한 발췌의 전체 개수.
    kept: usize,
}

/// 모두 보낼 수 있으면 모두, 아니면 about의 글과 관련된 것부터 양이 차도록 고른다. 맨 앞의 하나는 혼자 양을 넘어도 보낸다.
/// about은 글과 그 무게다. 확인한 발췌가 없으면 None이다.
pub fn choose(passages: Vec<Passage>, about: &[(&str, f64)], budget: &Budget) -> Option<Chosen> {
    let kept = passages.len();
    if kept == 0 {
        return None;
    }
    let mut picked = if budget.holds(&passages) { Vec::new() } else { ranked(&passages, about) };
    // 관련된 것이 하나도 없으면 자료에 있던 차례대로 보낸다.
    if picked.is_empty() {
        picked = (0..kept).collect();
    }
    let chars = budget.chars.max(size(&passages[picked[0]]));
    fill(&mut picked, &passages, &Budget { chars, ..*budget });
    // 읽기 쉽도록 자료에 있던 차례로 되돌린다.
    picked.sort_unstable();
    let mut passages: Vec<Option<Passage>> = passages.into_iter().map(Some).collect();
    Some(Chosen { passages: picked.into_iter().filter_map(|n| passages[n].take()).collect(), kept })
}

/// 관련된 것만, 관련이 큰 차례로 양이 차도록 고른 자리. 없으면 비어 있다.
pub fn related(passages: &[Passage], about: &[(&str, f64)], budget: &Budget) -> Vec<usize> {
    let mut picked = ranked(passages, about);
    fill(&mut picked, passages, budget);
    picked
}

fn fill(picked: &mut Vec<usize>, passages: &[Passage], budget: &Budget) {
    let mut left = budget.chars;
    picked.retain(|&n| {
        let size = size(&passages[n]);
        let fits = size <= left;
        if fits {
            left -= size;
        }
        fits
    });
    picked.truncate(budget.pieces);
}

fn size(passage: &Passage) -> usize {
    [&passage.name, &passage.place, &passage.text].iter().map(|text| text.chars().count()).sum()
}

/// 관련된 것만 관련이 큰 차례로.
fn ranked(passages: &[Passage], about: &[(&str, f64)]) -> Vec<usize> {
    let texts: Vec<String> =
        passages.iter().map(|passage| fold(&format!("{}\n{}", passage.place, passage.text))).collect();
    let scores = scores(&texts, about);
    let mut related: Vec<usize> = (0..texts.len()).filter(|&n| scores[n] > 0.0).collect();
    related.sort_by(|&a, &b| scores[b].total_cmp(&scores[a]).then(a.cmp(&b)));
    related
}

/// 글마다 about과 겹치는 만큼의 점수. 드문 낱말일수록 무겁게 센다. 겹치지 않으면 0이다. texts는 fold를 거친 글이어야 한다.
fn scores(texts: &[String], about: &[(&str, f64)]) -> Vec<f64> {
    let mut scores = vec![0.0; texts.len()];
    for (text, weight) in about {
        for term in topic_terms(text) {
            let found: Vec<usize> = (0..texts.len()).filter(|&n| texts[n].contains(&term)).collect();
            let rarity = ((texts.len() + 1) as f64 / (found.len() + 1) as f64).ln() + 0.1;
            for n in found {
                scores[n] += weight * rarity;
            }
        }
    }
    scores
}

/// 보드가 양을 넘으면 그룹은 모두 두고, about과 관련된 글과 그룹마다 나중에 적은 글부터 남긴다. 덜어 냈으면 true다.
pub fn trim_board(board: &mut Value, about: &[(&str, f64)]) -> bool {
    struct Note {
        group: usize,
        key: &'static str,
        /// 그 그룹의 마지막 글이면 1.
        from_end: usize,
        value: Value,
    }
    let chars = |value: &Value| value.to_string().chars().count();
    if chars(board) <= BOARD_CHARS {
        return false;
    }
    let mut notes = Vec::new();
    for (group, one) in board.as_array_mut().into_iter().flatten().enumerate() {
        for key in ["notes", "imported"] {
            let list = one.get_mut(key).and_then(Value::as_array_mut).map(mem::take).unwrap_or_default();
            let count = list.len();
            notes.extend(list.into_iter().enumerate().map(|(n, value)| Note { group, key, from_end: count - n, value }));
        }
    }
    let text_of = |note: &Note| fold(note.value["text"].as_str().or(note.value.as_str()).unwrap_or_default());
    let scores = scores(&notes.iter().map(text_of).collect::<Vec<_>>(), about);
    let mut order: Vec<usize> = (0..notes.len()).collect();
    order.sort_by(|&a, &b| scores[b].total_cmp(&scores[a]).then(notes[a].from_end.cmp(&notes[b].from_end)));

    let mut left = BOARD_CHARS.saturating_sub(chars(board)).max(BOARD_NOTES_LEAST);
    let mut kept = vec![false; notes.len()];
    for n in order {
        let size = chars(&notes[n].value) + 1;
        if size <= left {
            left -= size;
            kept[n] = true;
        }
    }
    let mut omitted = vec![0; board.as_array().map_or(0, Vec::len)];
    for (note, kept) in notes.into_iter().zip(kept) {
        match board[note.group][note.key].as_array_mut() {
            Some(list) if kept => list.push(note.value),
            _ => omitted[note.group] += 1,
        }
    }
    for (one, &count) in board.as_array_mut().into_iter().flatten().zip(&omitted) {
        if count > 0 {
            one["omitted"] = json!(count);
        }
        if one["imported"].as_array().is_some_and(Vec::is_empty) {
            one.as_object_mut().map(|one| one.remove("imported"));
        }
    }
    omitted.iter().any(|&count| count > 0)
}

/// 이번에 질문을 만들 작업은 그대로 두고, 나머지는 about과 관련된 말만 남긴다.
pub fn trim_past(past: &mut Value, about: &[(&str, f64)]) {
    for work in past.as_array_mut().into_iter().flatten().filter(|work| work["ask"] != true) {
        let Some(lines) = work["lines"].as_array_mut().filter(|lines| lines.len() > PAST_LINES) else { continue };
        let texts: Vec<String> = lines.iter().map(|line| fold(line.as_str().unwrap_or_default())).collect();
        let scores = scores(&texts, about);
        let mut order: Vec<usize> = (0..lines.len()).collect();
        order.sort_by(|&a, &b| scores[b].total_cmp(&scores[a]).then(a.cmp(&b)));
        let dropped = order.split_off(PAST_LINES);
        order.sort_unstable();
        *lines = order.into_iter().map(|n| lines[n].take()).collect();
        work["omitted"] = json!(dropped.len());
    }
}

/// AI에 보내는 글의 목록. 번호는 1부터다.
pub fn numbered(passages: &[Passage]) -> Value {
    let list = passages.iter().enumerate().map(|(n, passage)| {
        let mut one = json!({ "id": n + 1, "name": passage.name, "place": passage.place, "text": passage.text });
        if let Some(who) = passage.who {
            one["speaker"] = json!(match who {
                Who::Me => "나",
                Who::Ai => "AI",
                Who::Unknown => "불명",
            });
        }
        one
    });
    list.collect()
}

/// AI가 근거로 든 번호 가운데 보낸 것만, 작은 것부터 한 번씩.
pub fn known(numbers: &[i64], sent: usize) -> Vec<i64> {
    (1..=sent as i64).filter(|n| numbers.contains(n)).collect()
}

impl Chosen {
    /// AI에 보낼 형식. 지시문은 material-prompt.md에 있다.
    pub fn put_into(&self, request: &mut Value) {
        request["materials"] = numbered(&self.passages);
        request["materials_omitted"] = json!(self.kept - self.passages.len());
    }

    /// 보낸 발췌의 목록. 근거로 든 것에만 글을 남긴다. 보내지 않은 번호는 버린다.
    pub fn cite(&self, numbers: &[i64]) -> Material {
        let numbers = known(numbers, self.passages.len());
        let numbered = self.passages.iter().zip(1i64..);
        let sent = numbered.map(|(passage, n)| SentPiece {
            source: passage.source.clone(),
            name: passage.name.clone(),
            place: passage.place.clone(),
            text: numbers.contains(&n).then(|| passage.text.clone()),
        });
        let mut sent: Vec<SentPiece> = sent.collect();
        sent.sort_by_key(|piece| Reverse(piece.text.is_some()));
        Material { kept: self.kept, sent }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 양을_넘는_보드만_관련된_글과_나중_글을_남겨_줄인다() {
        let mut small = json!([{ "id": "g1", "name": "일정", "notes": ["하루에 한 곳만"] }]);
        let before = small.clone();
        assert!(!trim_board(&mut small, &[("숙소", 1.0)]));
        assert_eq!(small, before);

        let mut notes: Vec<String> = (0..200).map(|n| format!("걷는 길에 대해 적은 글 {n}")).collect();
        notes[3] = "숙소는 역에서 가까운 곳".into();
        let mut board = json!([
            { "id": "g1", "name": "일정", "notes": notes },
            { "id": "g2", "name": "숙소", "notes": [], "imported": [{ "speaker": "AI", "text": "역 앞".repeat(600) }] },
        ]);
        assert!(trim_board(&mut board, &[("숙소", 1.0)]));
        assert!(board.to_string().chars().count() <= BOARD_CHARS + 2 * ",\"omitted\":999".len());
        let kept = board[0]["notes"].as_array().unwrap();
        assert_eq!((&kept[0], kept.last().unwrap()), (&json!(notes[3]), &json!(notes[199])));
        assert_eq!(board[0]["omitted"], 200 - kept.len());
        assert_eq!(board[1], json!({ "id": "g2", "name": "숙소", "notes": [], "omitted": 1 }));
    }

    #[test]
    fn 이미_물은_지난_작업만_관련된_말을_남겨_줄인다() {
        let lines = ["나: 예산", "AI: 일정", "나: 숙소 후보", "AI: 숙소 위치"];
        let mut past = json!([{ "ask": true, "lines": lines }, { "ask": false, "lines": lines }]);
        trim_past(&mut past, &[("숙소", 1.0)]);
        assert_eq!(past[0], json!({ "ask": true, "lines": lines }));
        assert_eq!(past[1], json!({ "ask": false, "lines": lines[2..], "omitted": 2 }));
    }

    #[test]
    fn 혼자_양을_넘는_발췌도_하나는_보낸다() {
        let passage = |text: String| Passage { source: "s1".into(), name: "자료".into(), place: "1쪽".into(), text, who: None };
        let passages = vec![passage("짧은 글".into()), passage("숙소 ".repeat(50))];
        let chosen = choose(passages, &[("숙소", 1.0)], &Budget { chars: 100, pieces: 4 }).unwrap();
        assert_eq!((chosen.kept, chosen.passages.len()), (2, 1));
        assert!(chosen.passages[0].text.starts_with("숙소"));
    }

    #[test]
    fn korean_taken_apart_is_still_related() {
        let texts = |text: &str| Passage { source: String::new(), name: String::new(), place: String::new(), text: text.into(), who: None };
        assert_eq!(ranked(&[texts("다른 글"), texts("\u{1112}\u{116c}\u{110b}\u{1174}")], &[("회의", 1.0)]), [1]);
    }
}
