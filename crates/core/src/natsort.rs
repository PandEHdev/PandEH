//! Natural ordering: digit runs compare numerically (`2.jpg` before `10.jpg`),
//! everything else compares ASCII-case-insensitively.

use std::cmp::Ordering;

pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (ab, bb) = (a.as_bytes(), b.as_bytes());
    let (mut i, mut j) = (0, 0);
    while i < ab.len() && j < bb.len() {
        if ab[i].is_ascii_digit() && bb[j].is_ascii_digit() {
            let si = i;
            while i < ab.len() && ab[i].is_ascii_digit() {
                i += 1;
            }
            let sj = j;
            while j < bb.len() && bb[j].is_ascii_digit() {
                j += 1;
            }
            let da = trim_zeros(&ab[si..i]);
            let db = trim_zeros(&bb[sj..j]);
            match da.len().cmp(&db.len()).then_with(|| da.cmp(db)) {
                Ordering::Equal => {}
                o => return o,
            }
        } else {
            let ca = ab[i].to_ascii_lowercase();
            let cb = bb[j].to_ascii_lowercase();
            if ca != cb {
                return ca.cmp(&cb);
            }
            i += 1;
            j += 1;
        }
    }
    (ab.len() - i).cmp(&(bb.len() - j)).then_with(|| a.cmp(b))
}

fn trim_zeros(d: &[u8]) -> &[u8] {
    let n = d.iter().take_while(|&&c| c == b'0').count();
    &d[n.min(d.len().saturating_sub(1))..]
}

/// A title (or a folder's name) as a key that sorts the way a shelf would, compared byte by
/// byte: `Title`, `Title | Its translation`, `Title Ch. 2-4`, `Title Ch. 10`. It is read as
/// words and numbers. What stands in brackets, or after a `|`, comes after the name itself, so
/// a name without a number is always above the same name with one; numbers compare as
/// numbers; and punctuation and case don't count.
pub fn title_key(title: &str) -> Vec<u8> {
    // In this order: the end of a part, a number, a word.
    const PART: u8 = 1;
    const NUMBER: u8 = 2;
    const WORD: u8 = 3;
    let mut key = Vec::with_capacity(title.len() + 8);
    for (n, part) in parts(title).iter().enumerate() {
        if n > 0 {
            key.push(PART);
        }
        for t in part {
            if t.starts_with(|c: char| c.is_ascii_digit()) {
                let d = trim_zeros(t.as_bytes());
                key.push(NUMBER);
                key.push(d.len().min(255) as u8);
                key.extend_from_slice(d);
            } else {
                key.push(WORD);
                key.extend_from_slice(t.as_bytes());
                // Ends the word: "hen" before "henna".
                key.push(0);
            }
        }
    }
    key
}

/// The words (lower case) and numbers of each part of a title: the name, then what stands in
/// brackets, between `~` or after a `|`, in the order written. Parts with neither are left out.
fn parts(title: &str) -> Vec<Vec<String>> {
    let mut out: Vec<Vec<String>> = vec![Vec::new()];
    let mut token = String::new();
    let end = |token: &mut String, out: &mut Vec<Vec<String>>| {
        if !token.is_empty() {
            out.last_mut()
                .expect("never empty")
                .push(std::mem::take(token));
        }
    };
    for c in title.chars() {
        // Full-width digits, as Japanese titles have them.
        let c = match c {
            '０'..='９' => char::from(b'0' + (c as u32 - '０' as u32) as u8),
            c => c,
        };
        match c {
            '|' | '｜' | '[' | ']' | '(' | ')' | '{' | '}' | '（' | '）' | '［' | '］' | '【'
            | '】' | '~' | '〜' | '～' | '=' => {
                end(&mut token, &mut out);
                if out.last().is_some_and(|p| !p.is_empty()) {
                    out.push(Vec::new());
                }
            }
            // Inside a word: "don't" is one.
            '\'' | '’' | '‘' | '`' => {}
            c if c.is_alphanumeric() => {
                let was_number = token.ends_with(|t: char| t.is_ascii_digit());
                if !token.is_empty() && was_number != c.is_ascii_digit() {
                    end(&mut token, &mut out);
                }
                token.extend(c.to_lowercase());
            }
            _ => end(&mut token, &mut out),
        }
    }
    end(&mut token, &mut out);
    if out.len() > 1 && out.last().is_some_and(Vec::is_empty) {
        out.pop();
    }
    out
}

/// Whether two titles are of one work, whatever chapters or volumes each says it holds:
/// `Title Ch. 1-3`, `Title 8` and `Title | Its translation` are.
pub fn same_series(a: &str, b: &str) -> bool {
    let name = |title: &str| -> Vec<Vec<String>> {
        parts(title)
            .into_iter()
            .map(|p| {
                p.into_iter()
                    .filter(|t| {
                        !t.starts_with(|c: char| c.is_ascii_digit())
                            && !NUMBERING.contains(&t.as_str())
                    })
                    .collect::<Vec<_>>()
            })
            .collect()
    };
    let (a, b) = (name(a), name(b));
    match (a.first(), b.first()) {
        (Some(x), Some(y)) => !x.is_empty() && x == y,
        _ => false,
    }
}

/// Words that only introduce a chapter's or volume's number.
const NUMBERING: [&str; 22] = [
    "ch", "chap", "chapter", "chapters", "vol", "vols", "volume", "volumes", "part", "parts", "pt",
    "ep", "episode", "episodes", "no", "pg", "page", "pages", "第", "話", "巻", "章",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orders_numbers_naturally() {
        let mut v = vec![
            "10.jpg",
            "2.jpg",
            "1.jpg",
            "page_010.png",
            "page_9.png",
            "A.jpg",
            "b.jpg",
            "001.jpg",
            "01.jpg",
        ];
        v.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(
            v,
            vec![
                "001.jpg",
                "01.jpg",
                "1.jpg",
                "2.jpg",
                "10.jpg",
                "A.jpg",
                "b.jpg",
                "page_9.png",
                "page_010.png"
            ]
        );
    }

    #[test]
    fn handles_edges() {
        assert_eq!(natural_cmp("", ""), Ordering::Equal);
        assert_eq!(natural_cmp("a", "a1"), Ordering::Less);
        assert_eq!(natural_cmp("a000", "a0"), Ordering::Greater); // numerically equal, tie broken by bytes
        assert_eq!(
            natural_cmp("99999999999999999999999", "100000000000000000000000"),
            Ordering::Less
        );
    }

    #[test]
    fn a_title_without_a_number_comes_before_the_same_one_with_a_number() {
        let sorted = [
            "Amber Lane",
            "Amber Lane | The Lane of Amber",
            "Amber Lane [English]",
            "Amber Lane ~Evening~",
            "Amber Lane 2 | The Lane of Amber 2",
            "amber lane 10",
            "Amber Lane Ch. 2-4",
            "Amber Lane Ch. 2-4 | The Lane of Amber Ch. 2-4",
            "Amber Lane Ch.5-7",
            "Amber Lane Ch. 10",
            "Amber Lanes",
            "\"Blue\" Harbor",
        ];
        // The parts after the name keep the order of their words.
        let mut v = sorted.to_vec();
        v.sort_by_key(|t| title_key(t));
        let at = |t: &str| v.iter().position(|x| *x == t).unwrap();
        for plain in &sorted[..4] {
            for numbered in &sorted[4..10] {
                assert!(at(plain) < at(numbered), "{plain} / {numbered}: {v:?}");
            }
        }
        assert_eq!(v[0], sorted[0]);
        assert_eq!(v[4..], sorted[4..]);
        // Folder names too, their circle and artist first.
        let folder = |t: &str| title_key(&format!("(C99) [Circle (Artist)] {t} [English]"));
        assert!(folder("Amber Lane") < folder("Amber Lane 2"));
        assert!(folder("Amber Lane 2") < folder("Amber Lane 10"));
        assert!(title_key("第２話") < title_key("第10話"));
        assert!(title_key("").is_empty() && title_key("!?").is_empty());
    }

    #[test]
    fn a_series_is_known_whatever_chapters_it_holds() {
        for (a, b) in [
            ("Amber Lane 1-3", "Amber Lane"),
            (
                "Amber Lane Ch. 1-2",
                "Amber Lane | The Lane of Amber Ch. 1-8",
            ),
            ("amber lane part 3", "Amber Lane Part 1-3 [Complete]"),
            ("Amber Lane Vol.1", "Amber-Lane"),
        ] {
            assert!(same_series(a, b), "{a} / {b}");
        }
        for (a, b) in [
            ("Amber Lane", "Amber Lanes"),
            ("Amber Lane Ch. 2", "Collected Stories"),
            ("Ch. 2", "3"),
            ("", ""),
        ] {
            assert!(!same_series(a, b), "{a} / {b}");
        }
    }
}
