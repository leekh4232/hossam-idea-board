//! 보내도 된다고 확인한 발췌에서 이번에 보낼 것을 고르고, AI가 근거로 든 번호를 확인한다.
//! 대화와 만들기가 함께 쓴다. 이 컴퓨터 안에서만 고르며 AI를 부르지 않는다.

use crate::past::topic_terms;
use crate::read::Who;
use crate::store::{Material, SentPiece};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::cmp::Reverse;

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

/// 모두 보낼 수 있으면 모두, 아니면 about의 글과 관련된 것부터 양이 차도록 고른다.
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
    fill(&mut picked, &passages, budget);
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

/// 관련된 것만 관련이 큰 차례로. 드문 낱말일수록 무겁게 센다.
fn ranked(passages: &[Passage], about: &[(&str, f64)]) -> Vec<usize> {
    let texts: Vec<String> =
        passages.iter().map(|passage| format!("{}\n{}", passage.place, passage.text).to_lowercase()).collect();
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
    let mut related: Vec<usize> = (0..texts.len()).filter(|&n| scores[n] > 0.0).collect();
    related.sort_by(|&a, &b| scores[b].total_cmp(&scores[a]).then(a.cmp(&b)));
    related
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
