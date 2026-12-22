//! How text is cut into words for search and for the relevance filters.
//!
//! Chinese and Japanese put no spaces between words, and Korean glues particles to them. So a
//! run of such characters is cut into overlapping pairs: `知识管理` gives `知识`, `识管`, `管理`.

use std::collections::HashSet;
use tantivy::tokenizer::{
    LowerCaser, RemoveLongFilter, TextAnalyzer, Token, TokenStream, Tokenizer,
};

/// A Chinese, Japanese or Korean letter, with the marks `々`, `ー` and half-width kana.
pub fn is_cjk(c: char) -> bool {
    matches!(c,
        '\u{1100}'..='\u{11FF}'
        | '\u{3005}'..='\u{3007}'
        | '\u{3021}'..='\u{3029}'
        | '\u{3038}'..='\u{303B}'
        | '\u{3041}'..='\u{30FF}'
        | '\u{3131}'..='\u{318E}'
        | '\u{31F0}'..='\u{31FF}'
        | '\u{3400}'..='\u{4DBF}'
        | '\u{4E00}'..='\u{9FFF}'
        | '\u{A960}'..='\u{A97C}'
        | '\u{AC00}'..='\u{D7FB}'
        | '\u{F900}'..='\u{FAFF}'
        | '\u{FF66}'..='\u{FFDC}'
        | '\u{16FE2}'..='\u{16FF1}'
        | '\u{1AFF0}'..='\u{1B167}'
        | '\u{20000}'..='\u{3FFFF}')
        && c.is_alphanumeric()
}

/// The words of `text`: split at everything that is not a letter or digit, with each CJK run
/// cut out and given as overlapping pairs. A run of one gives that character.
pub fn pieces(text: &str) -> impl Iterator<Item = &str> {
    let mut before = None;
    text.char_indices().filter_map(move |(start, c)| {
        let previous = before.replace(c).filter(|p: &char| p.is_alphanumeric());
        if !c.is_alphanumeric() {
            return None;
        }
        let rest = &text[start..];
        let len = if is_cjk(c) {
            match rest.chars().nth(1).filter(|next| is_cjk(*next)) {
                Some(next) => c.len_utf8() + next.len_utf8(),
                None if previous.is_some_and(is_cjk) => return None,
                None => c.len_utf8(),
            }
        } else if previous.is_some_and(|p| !is_cjk(p)) {
            return None;
        } else {
            word_end(rest)
        };
        Some(&rest[..len])
    })
}

fn word_end(text: &str) -> usize {
    text.find(|c: char| !c.is_alphanumeric() || is_cjk(c))
        .unwrap_or(text.len())
}

/// The distinct terms that `term` makes of the words of `text`. Of two CJK pairs that overlap
/// only the first counts, because both come from one word: `管理学` is one, `知识管理` two.
/// Katakana and Korean words are long, so there a whole chain of pairs is one word.
pub fn distinct_words(text: &str, term: impl Fn(&str) -> Option<String>) -> HashSet<String> {
    let mut counted_to = 0;
    let mut found = HashSet::new();
    for piece in pieces(text) {
        let Some(term) = term(piece) else { continue };
        let start = piece.as_ptr() as usize - text.as_ptr() as usize;
        let overlaps = start < counted_to;
        if !overlaps || piece.chars().all(is_kana_or_hangul) {
            counted_to = start + piece.len();
        }
        if !overlaps {
            found.insert(term);
        }
    }
    found
}

fn is_kana_or_hangul(c: char) -> bool {
    is_cjk(c)
        && !matches!(c, '\u{3005}'..='\u{303B}' | '\u{3400}'..='\u{9FFF}' | '\u{F900}'..='\u{FAFF}' | '\u{20000}'..)
}

/// Characters that make a pair say nothing about the topic: pronouns, question words and
/// particles. A character that often forms nouns (`私` in `隐私`, `し` in `話し方`) must not be
/// here: its few function pairs go in `FILLER_PAIRS`.
const FILLER_CHARS: &str = "的了吗嗎呢啊么麼们們这這那怎哪什我你您他她它是很也没沒\
    のはをがにとでもへやなだ";
/// The same for the end of a pair: Korean particles and verb endings, and `不` as in `是不是`.
const FILLER_ENDINGS: &str = "을를은는에했할까不";
/// Nouns that happen to have one of these characters.
const TOPIC_PAIRS: &[&str] = &[
    "目的", "的士", "吉他", "维他", "維他", "自我", "怪我", "我慢", "旦那", "那覇", "友だ", "가을",
    "마을", "노을", "고을", "역할", "분할", "관할", "수은", "누에", "로에",
];
const FILLER_PAIRS: &[&str] = &[
    // Chinese
    "一个", "一個", "一些", "一下", "以及", "或者", "还有", "還有", "因为", "因為", "为了", "所以",
    "如果", "如何", "可以", "应该", "應該", "需要", "可能", "能够", "能夠", "已经", "已經", "现在",
    "現在", "时候", "時候", "自己", "大家", "知道", "觉得", "覺得", "有关", "有關", "关于", "關於",
    "哪里", "多少", "几个", "幾個", "进行", "進行", "通过", "通過", "之前", "之后", "之後", "以后",
    "以後", "以前", "并且", "然后", "然後", "告诉", "告訴", "请问", "請問", "东西", "東西", "开始",
    "開始", "一样", "一樣", "同样", "同樣", "好吧", "走吧", "任何", "为何", "為何", "何时", "何時",
    "比较", "比較", "最好", "必要", "不会", "不會", "不能", "不要", "不想", "不用", "不好", "不到",
    "不可", "不得", "不过", "不過", "不知", "不同", "不再", "不对", "不對", "不够", "不夠", "不太",
    "不如", "不行", "不应", "不應", "不敢", "不少", "不多", "不错", "不錯", "不论", "不論", "不管",
    "不但", "不仅", "不僅", "不只", "不必", "不需", "不一", "为什", "為什", "还能", "還能", "还要",
    "還要", "还会", "還會", "方法", "办法", "辦法", // Japanese
    "何か", "何人", "何度", "何回", "何年", "何日", "何月", "何曜", "私た", "少し", "新し", "欲し",
    "同じ", "思う", "思い", "思っ", "行う", "行い", "行っ", "場合", "教え", "言う", "言っ", "今日",
    "今回", "始め", "始ま", "作り", "作る", // Korean
    "그리", "리고", "그런", "이런", "저런", "우리", "제가", "내가", "나의", "대한", "대해", "위해",
    "위한", "때문", "같은", "같이", "모든", "어떤", "어떻", "떻게", "무엇", "무슨", "언제", "어디",
    "누가", "얼마", "마나", "에서", "에게", "으로", "까지", "부터", "하고", "하는", "하면", "하나",
    "하기", "하지", "하게", "하자", "해야", "해서", "해요", "해줘", "합니", "한다", "됩니", "되는",
    "되어", "된다", "됐다", "입니", "습니", "니다", "니까", "나요", "까요", "세요", "어요", "아요",
    "예요", "이다", "있는", "있다", "있어", "있나", "있습", "있을", "없는", "없다", "었다", "았다",
    "였다", "지만", "려면", "인가", "인지", "것이", "수가", "주세", "알려", "려줘", "뭐야", "거야",
    "야하", "야할", "어야", "아야", "다음", "시작", "만들", "이가", "는데", "는지", "는가", "은데",
    "은지", "을지", "을게", "할지", "할게", "에는", "에도", "했어", "했다", "했던", "했지", "했나",
    "방법", "이유", "싶어",
];
/// Characters that say nothing about the topic when they stand alone.
const FILLER_ALONE: &str = "一二三四五六七八九十百千万两兩几幾些多少大小好有在和跟把给給被会會能要想去来來做用\
    说說看对對就都还還又再与與从從到向最更太早晚年月日天次度个個上下中里裡内外前后後时時人方今何私事物\
    行思言見出入作使始教知持合得着着过過吧样樣不办辦请請让讓嗯哦哈続无無良老\
    게거것수때더안못잘왜몇또그이저내네제나너뭐누해돼되하있없좋같한된될등및가와과도만보주오사살알싶싫많응\
    말일년월시분원명번달아";
/// Korean subject particles. Only at the end of a run: `집이` is `집`, but `다이어트` is one word.
/// Chinese has no such rule: `猫会` ("cats can") looks the same as `社会` ("society").
const SUBJECT_PARTICLES: &str = "이가";

/// Whether a piece is a CJK one that unrelated texts share: a single character, a pair of
/// hiragana (`です`, `から`) or a pair with a question word or particle.
/// shortcut: words in hiragana only (`りんご`) count as filler too, use a real word list if
/// questions about such words miss their notes.
pub fn is_filler(piece: &str) -> bool {
    let mut chars = piece.chars();
    let Some(first) = chars.next().filter(|c| is_cjk(*c)) else {
        return false;
    };
    let Some(second) = chars.next() else {
        return true;
    };
    let hiragana = |c: char| ('\u{3041}'..='\u{309F}').contains(&c);
    let is_function_pair = hiragana(first) && hiragana(second)
        || FILLER_CHARS.contains([first, second])
        || FILLER_ENDINGS.contains(second)
        || FILLER_PAIRS.contains(&piece);
    is_function_pair && !TOPIC_PAIRS.contains(&piece)
}

/// The words of one Chinese character or Korean syllable, which no pair shows: `猫` in
/// `猫怎么养`, `집` in `집을`. Look for them anywhere in a text: `养猫` is about `猫` too.
pub fn lone_characters(text: &str) -> HashSet<char> {
    let mut before = None;
    text.char_indices()
        .filter_map(|(at, c)| is_lone(before.replace(c), &text[at..]).then_some(c))
        .collect()
}

/// Whether the first character of `rest` is a word on its own after the character `before`.
fn is_lone(before: Option<char>, rest: &str) -> bool {
    let mut chars = rest.chars();
    let (Some(c), after, third) = (chars.next(), chars.next(), chars.next()) else {
        return false;
    };
    let is_function_pair = |text: &str| {
        let end = text.char_indices().nth(2).map_or(text.len(), |(at, _)| at);
        FILLER_PAIRS.contains(&&text[..end])
    };
    let is_kana =
        matches!(c, '\u{3041}'..='\u{30FF}' | '\u{31F0}'..='\u{31FF}' | '\u{FF66}'..='\u{FF9F}');
    let is_grammar = [FILLER_CHARS, FILLER_ENDINGS, FILLER_ALONE]
        .iter()
        .any(|list| list.contains(c));
    if !is_cjk(c) || is_kana || is_grammar || is_function_pair(rest) {
        return false;
    }
    let ends_word = |c: char| !is_cjk(c) || FILLER_CHARS.contains(c);
    let may_follow = |c: char| SUBJECT_PARTICLES.contains(c) && !third.is_some_and(is_cjk);
    before.is_none_or(|c| ends_word(c) || ('\u{3041}'..='\u{309F}').contains(&c))
        && (after.is_none_or(|c| ends_word(c) || FILLER_ENDINGS.contains(c) || may_follow(c))
            || is_function_pair(&rest[c.len_utf8()..]))
}

/// A Tantivy query with every CJK run cut into pairs and lone characters. Tantivy reads a run
/// as one exact phrase, so a whole question would find only notes that repeat it. Quoted text
/// stays exact, and so does a word with an operator, which would apply to its first pair only.
pub fn cut_query(query: &str) -> String {
    let joins_words = query
        .split_whitespace()
        .any(|word| matches!(word, "AND" | "OR" | "NOT"))
        || ["+(", "-(", ":("].iter().any(|group| query.contains(group));
    if !query.contains(is_cjk) || joins_words {
        return query.to_string();
    }
    let mut cut = String::new();
    let mut quote = None;
    let mut has_operator = false;
    let mut previous: Option<char> = None;
    let mut run = 0;
    let mut lone = Vec::new();
    // Two characters are most likely one word that someone looks up.
    let is_question = query.trim().chars().nth(2).is_some();
    for (at, c) in query.char_indices() {
        if quote.is_none() && previous.is_none_or(char::is_whitespace) {
            let word = query[at..].split_whitespace().next().unwrap_or_default();
            has_operator =
                word.trim_start_matches('(').starts_with(['+', '-']) || word.contains(':');
        }
        if quote == Some(c) {
            quote = None;
        } else if quote.is_none()
            && (c == '"' || c == '\'' && !previous.is_some_and(char::is_alphanumeric))
        {
            quote = Some(c);
        }
        let exact = quote.is_some() || has_operator;
        if let Some(previous) = previous.filter(|p| !exact && p.is_alphanumeric()) {
            if c.is_alphanumeric() && is_cjk(c) != is_cjk(previous) {
                cut.push(' ');
            } else if is_cjk(c) && run >= 2 {
                cut.extend([' ', previous]);
            }
        }
        let after = query[at + c.len_utf8()..].chars().next();
        let in_run = run > 0 || after.is_some_and(is_cjk);
        if is_question && !exact && in_run && is_lone(previous, &query[at..]) {
            lone.push(c);
        }
        run = if is_cjk(c) { run + 1 } else { 0 };
        cut.push(c);
        previous = Some(c);
        if quote.is_none() && after.is_none_or(char::is_whitespace) {
            cut.extend(lone.drain(..).flat_map(|c| [' ', c]));
        }
    }
    cut
}

/// Make `index` give each CJK character its own token and everything else as Tantivy's own
/// "default" does. It takes that name, so the schema of existing indexes stays valid.
pub fn register_tokenizer(index: &tantivy::Index) {
    index.tokenizers().register(
        "default",
        TextAnalyzer::builder(CjkTokenizer::default())
            .filter(RemoveLongFilter::limit(40))
            .filter(LowerCaser)
            .build(),
    );
}

#[derive(Clone, Default)]
struct CjkTokenizer {
    token: Token,
}

struct CjkTokenStream<'a> {
    text: &'a str,
    token: &'a mut Token,
}

impl Tokenizer for CjkTokenizer {
    type TokenStream<'a> = CjkTokenStream<'a>;
    fn token_stream<'a>(&'a mut self, text: &'a str) -> CjkTokenStream<'a> {
        self.token.reset();
        CjkTokenStream {
            text,
            token: &mut self.token,
        }
    }
}

impl TokenStream for CjkTokenStream<'_> {
    fn advance(&mut self) -> bool {
        self.token.text.clear();
        self.token.position = self.token.position.wrapping_add(1);
        let done = self.token.offset_to;
        let found = self.text[done..]
            .char_indices()
            .find(|(_, c)| c.is_alphanumeric());
        let Some((skipped, c)) = found else {
            return false;
        };
        let from = done + skipped;
        let rest = &self.text[from..];
        let len = if is_cjk(c) {
            c.len_utf8()
        } else {
            word_end(rest)
        };
        self.token.offset_from = from;
        self.token.offset_to = from + len;
        self.token.text.push_str(&rest[..len]);
        true
    }

    fn token(&self) -> &Token {
        self.token
    }

    fn token_mut(&mut self) -> &mut Token {
        self.token
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Notes of one language: a question with the title and text of the note about it, and
    /// notes that no question is about but that use the same everyday words.
    pub(crate) struct CjkCase {
        pub related: &'static [(&'static str, &'static str, &'static str)],
        pub others: &'static [(&'static str, &'static str)],
    }

    impl CjkCase {
        /// Title and text of every note, those with a question first.
        pub(crate) fn notes(&self) -> impl Iterator<Item = (&'static str, &'static str)> {
            let related = self.related.iter().map(|(_, title, text)| (*title, *text));
            related.chain(self.others.iter().copied())
        }
    }

    pub(crate) const CJK_CASES: &[CjkCase] = &[
        CjkCase {
            related: &[
                ("知识管理怎么做？", "知识管理方法", "每天把读书笔记整理成卡片，再用链接连起来。"),
                ("我应该如何安排下个月的旅行预算？", "旅行预算表", "机票三千元，酒店五千元，餐饮每天两百元。"),
                ("上次面试为什么没有通过？", "面试复盘", "算法题答得太慢，面试官希望看到更多项目经验。"),
                ("怎么提高孩子的阅读兴趣？", "亲子阅读计划", "每晚睡前给孩子读二十分钟绘本，让他自己挑书，慢慢培养阅读兴趣。"),
                ("新产品什么时候发布比较好？", "新产品发布时间", "发布会定在九月，避开国庆假期，先给老客户试用。"),
                ("失眠的时候应该怎么办？", "改善睡眠", "失眠时不要看手机，固定起床时间，下午以后不喝咖啡。"),
                ("租房合同什么时候到期？", "租房合同", "合同到明年三月底，提前一个月通知房东就能退押金。"),
                ("怎样才能坚持跑步？", "跑步计划", "每周跑三次，每次三公里，晚上把跑鞋放在门口，早上起来就出门。"),
                ("公司的报销流程是什么？", "报销说明", "发票要在月底前交给财务，超过一千元需要经理签字。"),
                ("我对远程办公有什么看法？", "远程办公的利弊", "在家工作效率更高，但是和同事沟通变少了，我更喜欢每周去两天办公室。"),
                ("学日语用哪本教材比较好？", "日语学习笔记", "教材用大家的日语，每天背二十个单词，周末看一集动画练听力。"),
                ("猫不吃东西了怎么办？", "猫咪健康", "猫两天没有吃东西，医生说是肠胃炎，吃药三天就好了。"),
                ("怎么保护隐私？", "隐私", "手机应用只给必要的权限，不在网上填真实生日。"),
                ("吉他怎么学？", "吉他练习", "为什么换和弦总是慢？因为手指没有放松，每天应该练十分钟。"),
                ("几何怎么复习？", "几何笔记", "先背定理，再做辅助线的题目，错题每周重做一遍。"),
                ("附近有什么酒吧？", "酒吧清单", "河边那家有现场爵士乐，周五人多，要提前订位。"),
                ("样本够不够？", "样本量计算", "每组至少四十人，检验效力才能到八成。"),
                ("护照丢了怎么补办？", "证件备忘", "护照六月过期，补办要带照片和身份证，去出入境大厅预约。"),
                ("体检报告哪里有问题？", "年度体检结果", "血脂偏高，医生建议少吃油腻，三个月以后复查。"),
                ("茶怎么泡才好喝？", "绿茶冲泡心得", "水温八十度，先温杯，茶叶三克，第一泡倒掉。"),
                ("车什么时候要年检？", "车辆年检", "明年四月前要去检测站，带行驶证和保险单。"),
                ("团队士气低落怎么办？", "一对一谈话记录", "两位同事说加班太多，团队士气不高，希望目标更清楚。"),
                ("空调坏了找谁？", "家电维修电话", "空调和冰箱都由小区门口的李师傅修，上门费五十元。"),
                ("我的创业想法靠谱吗？", "创业点子评估", "做一个宠物寄养平台，最大的风险是信任和保险。"),
                ("牙疼怎么处理？", "看牙记录", "右下智齿发炎，牙医让我先吃消炎药，两周后拔掉。"),
                ("年终总结写什么？", "今年的工作成果", "年终总结要点：上线三个项目，客户续约率提高到九成。"),
                ("狗可以吃葡萄吗？", "养狗注意事项", "葡萄和巧克力对狗有毒，洋葱也不能喂。"),
                ("密码忘了怎么找回？", "账号安全", "密码都存在密码管理器里，恢复码打印出来放在抽屉。"),
                ("要不要买保险？", "家庭保险方案", "先买医疗险和意外险，寿险等有了孩子再考虑。"),
                ("会议太多怎么减少？", "减少会议的办法", "周三不开会，超过六个人的会议必须有议程。"),
                ("股票亏了该卖吗？", "投资纪律", "单只股票不超过总资金的一成，跌两成就止损。"),
                ("书房怎么布置？", "书房改造", "书桌靠窗，灯用暖光，书架到顶。"),
                ("客户投诉怎么回复？", "客服话术", "收到投诉先道歉，二十四小时内给出方案。"),
                ("花为什么老是死？", "养花失败总结", "浇水太勤，根都烂了，换成透气的花盆。"),
                ("简历要写几页？", "求职材料", "简历控制在一页，把最近的项目放在最前面。"),
                ("酒还能喝吗？", "戒酒日记", "医生说肝指标偏高，今年先不喝酒。"),
                ("微服务拆分有什么坑？", "系统架构复盘", "微服务拆得太细，排查问题要翻五个仓库，后来合并了两个。"),
            ],
            others: &[
                ("周末大扫除", "先收拾厨房，什么东西不用就扔掉，然后再想怎么摆家具。"),
                ("红烧肉做法", "五花肉切块焯水，应该用小火慢炖一个小时，这样才会入味。"),
                ("汽车保养记录", "机油已经换了，轮胎还可以再用一年，下次检查刹车片。"),
                ("给妈妈的生日礼物", "她说什么都不需要，我们还是买了一条围巾。"),
                ("阳台种番茄", "番茄需要很多阳光，如果叶子发黄，就可以少浇一点水。"),
            ],
        },
        CjkCase {
            related: &[
                ("知識管理はどうやって始めればいいですか？", "知識管理の始め方", "毎日の読書メモをカードにまとめて、関連する知識をリンクでつなぎます。"),
                ("来月の旅行の予算はいくらにすべきですか？", "京都旅行の予算", "新幹線が三万円、ホテルが四万円、食事は一日五千円の予定です。"),
                ("前回の面接で落ちた理由は何ですか？", "面接の振り返り", "面接官はもっと具体的な経験を聞きたかったようです。落ちた理由は準備不足だと思います。"),
                ("プロジェクト会議の資料はどこにありますか？", "プロジェクト会議の議事録", "会議の資料は共有フォルダに保存しました。次回は金曜日です。"),
                ("子どもの読書習慣をつけるにはどうしたらいいですか？", "寝る前の読書", "子どもが自分で絵本を選び、毎晩二十分読むと読書習慣がつきます。"),
                ("眠れないときはどうすればいいですか？", "睡眠の改善", "眠れない夜はスマホを見ません。午後はコーヒーを飲みません。"),
                ("賃貸契約はいつまでですか？", "賃貸契約の更新", "契約は来年三月末までで、一か月前に大家さんへ連絡すれば解約できます。"),
                ("ランニングを続けるコツはありますか？", "ランニング計画", "週に三回、三キロずつ走ります。夜のうちに靴を玄関に出しておきます。"),
                ("会社の経費精算はどうやるの？", "経費精算の手順", "領収書は月末までに経理へ出します。一万円を超えると部長の承認が必要です。"),
                ("リモートワークについて私はどう考えていますか？", "リモートワークの良し悪し", "家のほうが集中できますが、同僚との会話が減りました。週二日は出社したいです。"),
                ("英語の勉強にはどの教材がおすすめですか？", "英語学習メモ", "教材は一冊だけに絞り、毎日単語を二十個覚えます。週末は映画で聞き取りの練習をします。"),
                ("猫がご飯を食べないのですが大丈夫ですか？", "猫の健康", "猫が二日間ご飯を食べず、病院で胃腸炎と言われました。薬を三日飲んで治りました。"),
                ("話し方を直したい", "話し方のコツ", "ゆっくり、短い文で話す。結論を先に言う。"),
                ("引っ越しの手続きは何が必要？", "引っ越しチェックリスト", "役所に転出届を出し、電気と水道の停止を連絡する。"),
                ("薬はいつ飲むの？", "処方された薬", "朝食と夕食の後に一錠ずつ、一週間続ける。"),
                ("車を買い替えるべき？", "車の維持費", "車検と税金で年に二十万円かかる。走行距離は九万キロ。"),
                ("上司との関係に悩んでいます", "上司との面談メモ", "報告が遅いと言われた。週一回、十五分の進捗共有を提案した。"),
                ("歯が痛い", "歯医者の記録", "奥の虫歯を治療中。次の予約は十二日。"),
                ("確定申告のやり方を教えて", "確定申告の準備", "医療費の領収書と源泉徴収票をそろえ、三月十五日までに提出する。"),
                ("犬の散歩は一日何回？", "犬との暮らし", "散歩は朝と夕方の二回、夏はアスファルトが熱いので早朝にする。"),
                ("在庫が合わない原因は？", "在庫管理の問題点", "返品の入力が翌日になるため、棚卸しのたびに数がずれる。"),
                ("花粉症がつらい", "花粉症対策", "二月から薬を飲み始め、洗濯物は部屋干しにする。"),
                ("お茶のいれ方は？", "煎茶の淹れ方", "湯を七十度まで冷まし、一分待ってから注ぐ。お茶の葉は五グラム。"),
                ("貯金の目標はどれくらい？", "家計の見直し", "毎月五万円を貯金し、三年で二百万円をためる。"),
                ("本をどう整理しよう", "本棚の片付け", "読み終えた本は半年たったら売る。文庫だけ残す。"),
                ("新人の教育係になった", "新人教育の進め方", "最初の一週間は隣で作業を見せ、二週目から任せる。"),
                ("肩こりに効く体操ある？", "肩こり体操", "一時間ごとに肩を回し、首をゆっくり横に倒す。"),
                ("不動産の売り時はいつ？", "実家の売却", "不動産会社三社に査定を頼んだ。春に売り出すと高く売れやすい。"),
                ("バグの報告はどう書く？", "不具合報告の書式", "バグは再現手順、期待した動き、実際の動きの順に書く。"),
                ("夫婦げんかを減らしたい", "夫婦のルール", "寝る前に責めない。家事の分担は日曜に話し合う。"),
                ("味噌汁の具は何がいい？", "味噌汁の組み合わせ", "豆腐とわかめ、大根と油揚げ、なすとみょうが。"),
                ("パスワードを忘れた", "アカウント管理", "パスワードは管理アプリに保存し、復旧コードは金庫に入れた。"),
                ("部下の評価に迷っている", "評価面談の基準", "部下の成果は数字で、姿勢は具体的な行動で評価する。"),
            ],
            others: &[
                ("部屋の掃除", "まず台所から始めます。使わないものは捨ててください。"),
                ("肉じゃがの作り方", "じゃがいもを切って、弱火で二十分煮ます。味がしみておいしいです。"),
                ("車の点検", "オイルは交換しました。タイヤはまだ一年使えそうです。"),
                ("母の誕生日", "何もいらないと言っていましたが、マフラーを買うことにしました。"),
                ("ギターの練習", "コードを変えるのが遅いです。どうして指が動かないのでしょうか。"),
                ("ベランダのトマト", "葉が黄色くなったら、水を少なくしたほうがいいです。"),
            ],
        },
        CjkCase {
            related: &[
                ("지식 관리는 어떻게 시작하면 좋을까요?", "지식 관리 방법", "매일 독서 메모를 카드로 정리하고 서로 링크로 연결합니다."),
                ("다음 달 여행 예산은 얼마로 잡아야 하나요?", "제주 여행 예산", "항공권 이십만 원, 숙소 삼십만 원, 식비는 하루에 오만 원입니다."),
                ("지난 면접에서 왜 떨어졌나요?", "면접 복기", "면접관이 구체적인 경험을 더 듣고 싶어 했습니다. 준비가 부족해서 떨어졌습니다."),
                ("프로젝트 회의 자료는 어디에 있나요?", "프로젝트 회의록", "회의 자료는 공유 폴더에 저장했습니다. 다음 회의는 금요일입니다."),
                ("아이의 독서 습관을 어떻게 만들 수 있을까요?", "자기 전 독서", "아이가 직접 그림책을 고르게 하고 매일 밤 이십 분씩 읽으면 독서 습관이 생깁니다."),
                ("잠이 안 올 때는 어떻게 해야 하나요?", "수면 개선", "잠이 안 오면 휴대폰을 보지 않습니다. 오후에는 커피를 마시지 않습니다."),
                ("전세 계약은 언제 끝나요?", "전세 계약 정보", "계약은 내년 삼월 말까지이고 한 달 전에 집주인에게 알리면 됩니다."),
                ("달리기를 꾸준히 하려면 어떻게 해야 할까?", "달리기 계획", "일주일에 세 번, 삼 킬로미터씩 뜁니다. 밤에 운동화를 현관에 꺼내 둡니다."),
                ("회사 경비 처리는 어떻게 하나요?", "경비 처리 절차", "영수증은 월말까지 회계팀에 냅니다. 십만 원이 넘으면 팀장 승인이 필요합니다."),
                ("재택근무에 대해 나는 어떻게 생각하지?", "재택근무 장단점", "집에서 일하면 집중이 잘 되지만 동료와 대화가 줄었습니다. 일주일에 이틀은 출근하고 싶습니다."),
                ("영어 공부에는 어떤 교재가 좋아요?", "영어 학습 노트", "교재는 한 권만 정해서 보고 매일 단어를 스무 개 외웁니다. 주말에는 영화로 듣기 연습을 합니다."),
                ("고양이가 밥을 안 먹는데 어떡하죠?", "고양이 건강", "고양이가 이틀 동안 밥을 먹지 않아 병원에 갔더니 장염이라고 했습니다."),
                ("역할을 어떻게 나눌까?", "팀 역할", "민수는 기획, 지영은 디자인, 나는 개발을 맡는다."),
                ("가을에 뭐 하지?", "가을 여행", "시월 둘째 주에 설악산 단풍을 보러 간다."),
                ("집을 사는 게 좋을까요?", "주택 구매", "집을 사려면 대출 한도와 금리부터 확인한다."),
                ("이사 준비는 뭐부터 해야 해?", "이사 체크리스트", "이사 한 달 전에 업체 세 곳에서 견적을 받고 인터넷 이전을 신청한다."),
                ("차를 바꿀 때가 됐나?", "차 유지비", "보험료와 수리비로 일 년에 이백만 원이 든다. 주행 거리는 십만 킬로미터."),
                ("약은 언제 먹어?", "처방받은 약", "아침저녁 식후에 한 알씩 일주일 동안 먹는다."),
                ("상사와 갈등이 있어", "상사 면담 메모", "보고가 늦다는 말을 들었다. 매주 십오 분씩 진행 상황을 공유하기로 했다."),
                ("허리가 아플 때는?", "허리 통증 관리", "의자 높이를 낮추고 한 시간마다 일어나서 스트레칭을 한다."),
                ("연말정산 서류 뭐 필요해?", "연말정산 준비", "의료비 영수증과 기부금 내역을 모아 일월 말까지 제출한다."),
                ("개를 키워도 될까?", "반려견 입양 고민", "개는 하루 두 번 산책이 필요하고 병원비가 많이 든다."),
                ("재고가 안 맞는 이유", "재고 관리 문제", "반품 입력이 하루 늦어서 실사 때마다 숫자가 다르다."),
                ("비밀번호를 잊어버렸어", "계정 보안", "비밀번호는 관리 앱에 저장하고 복구 코드는 서랍에 넣어 두었다."),
                ("커피를 줄이고 싶어", "카페인 줄이기", "커피는 오전에 한 잔만 마시고 오후에는 보리차를 마신다."),
                ("돈을 어떻게 모을까?", "저축 계획", "월급날에 오십만 원을 먼저 떼어 적금에 넣는다. 남은 돈으로 생활한다."),
                ("책을 정리하는 방법", "책장 정리", "다 읽은 책은 반년 뒤에 중고로 판다."),
                ("신입 교육을 맡았어", "신입 교육 자료", "첫 주에는 옆에서 보여 주고 둘째 주부터 직접 맡긴다."),
                ("발표가 너무 떨려", "발표 연습", "첫 문장을 외우고 거울 앞에서 세 번 연습한다."),
                ("아파트를 지금 팔까?", "아파트 매도 검토", "양도세가 줄어드는 내년 봄에 내놓는 편이 낫다."),
                ("고객 불만에 뭐라고 답하지?", "고객 응대 문구", "불만을 들으면 먼저 사과하고 하루 안에 해결책을 알려 준다."),
                ("술을 끊을 수 있을까?", "금주 일기", "간 수치가 높아서 올해는 술을 마시지 않기로 했다."),
                ("된장찌개에는 뭘 넣지?", "된장찌개 재료", "두부, 애호박, 감자를 넣고 마지막에 청양고추를 넣는다."),
                ("서버 장애 원인이 뭐였지?", "서버 장애 보고서", "디스크가 가득 차서 로그를 쓰지 못했다. 알림 기준을 팔십 퍼센트로 낮췄다."),
                ("팀원 평가는 무엇을 기준으로 해?", "평가 면담 기준", "팀원의 성과는 숫자로, 태도는 구체적인 행동으로 평가한다."),
            ],
            others: &[
                ("방 청소", "먼저 부엌부터 시작합니다. 안 쓰는 물건은 버려야 합니다."),
                ("김치찌개 만들기", "돼지고기를 볶다가 물을 넣고 이십 분 동안 끓여야 합니다."),
                ("자동차 점검", "엔진 오일은 교체했습니다. 타이어는 일 년 더 쓸 수 있을 것 같습니다."),
                ("엄마 생일 선물", "아무것도 필요 없다고 하셨지만 목도리를 사기로 했어요."),
                ("기타 연습", "코드를 바꾸는 것이 왜 이렇게 느릴까요? 손가락에 힘이 들어가서 그렇습니다."),
                ("베란다 토마토", "잎이 노랗게 되면 물을 조금 적게 주는 것이 좋습니다."),
            ],
        },
    ];

    fn all(text: &str) -> Vec<&str> {
        pieces(text).collect()
    }

    #[test]
    fn cjk_runs_become_pairs_and_other_words_stay_whole() {
        assert_eq!(all("知识管理"), ["知识", "识管", "管理"]);
        assert_eq!(
            all("iPhone手机 3月 茶"),
            ["iPhone", "手机", "3", "月", "茶"]
        );
        assert_eq!(
            all("コーヒー、人々 ﾃｽﾄ"),
            ["コー", "ーヒ", "ヒー", "人々", "ﾃｽ", "ｽﾄ"]
        );
        assert_eq!(all("지식 관리는"), ["지식", "관리", "리는"]);
    }

    /// Every other character, between letters, digits and accents, splits as it did before.
    #[test]
    fn text_without_cjk_splits_as_before() {
        let index = tantivy::Index::create_in_ram(tantivy::schema::Schema::builder().build());
        let mut before = index.tokenizers().get("default").unwrap();
        register_tokenizer(&index);
        let mut now = index.tokenizers().get("default").unwrap();
        let mut text =
            String::from("Don't re-read naïve Ünïcode's 3.14 v2_final x86 ÉCOLE İstanbul ");
        text.push_str(&format!("{} {}\n", "x".repeat(40), "y".repeat(39)));
        for c in ('\0'..='\u{1FFFF}').filter(|c| !is_cjk(*c)) {
            text.extend(['a', c, 'É', ' ', '9', c, ' ']);
        }
        let old = text
            .split(|c: char| !c.is_alphanumeric())
            .filter(|word| !word.is_empty());
        assert!(pieces(&text).eq(old));
        assert!(!pieces(&text).any(is_filler));
        assert_eq!(
            cut_query("(what's \"a b\" -c) d:e"),
            "(what's \"a b\" -c) d:e"
        );

        let (mut before, mut now) = (before.token_stream(&text), now.token_stream(&text));
        while before.advance() {
            assert!(now.advance());
            assert_eq!(before.token(), now.token());
        }
        assert!(!now.advance());
    }

    #[test]
    fn is_cjk_covers_the_unicode_scripts() {
        let scripts = regex::Regex::new(r"[\p{Han}\p{Hiragana}\p{Katakana}\p{Hangul}]").unwrap();
        // The regex crate may know fewer of the rare characters above U+FFFF than `char` does.
        let letters: String = ('\0'..=char::MAX).filter(|c| c.is_alphanumeric()).collect();
        let missed: String = scripts
            .find_iter(&letters)
            .map(|found| found.as_str())
            .filter(|found| !found.contains(is_cjk))
            .collect();
        assert_eq!(missed, "");
        let extra: String = letters
            .chars()
            .filter(|c| {
                *c <= '\u{FFFF}' && is_cjk(*c) && !scripts.is_match(c.encode_utf8(&mut [0; 4]))
            })
            .collect();
        assert_eq!(extra, "〆ーｰﾞﾟ");
    }

    #[test]
    fn a_character_that_forms_nouns_does_not_make_a_pair_filler() {
        let nouns = "隐私 酒吧 几何 样本 吉他 目的 不足 話し し方 高さ 怪我 역할 가을";
        for noun in nouns.split(' ') {
            assert!(!is_filler(noun), "{noun}");
        }
        for pair in "我的 如何 其他 一样 是不 不会 です 何か 할까 을까 집을".split(' ')
        {
            assert!(is_filler(pair), "{pair}");
        }
    }

    #[test]
    fn one_character_words_are_found_between_function_words() {
        let lone = |text: &str| {
            let mut found: Vec<char> = lone_characters(text).into_iter().collect();
            found.sort_unstable();
            String::from_iter(found)
        };
        assert_eq!(lone("猫怎么养？"), "养猫");
        assert_eq!(lone("花为什么死"), "死花");
        assert_eq!(lone("薬はいつですか"), "薬");
        assert_eq!(lone("집을 사는 게 좋을까요?"), "집");
        assert_eq!(lone("知识管理怎么做 plain トイレ 什么时候 어떻게 机会"), "");
        assert_eq!(lone("집이 차가 다이어트로 데이터"), "집차");
        assert_eq!(lone("京都のホテル 成都旅行 社会保険 智能手表"), "");
        assert_eq!(lone("旅行计划有哪些？ 예약은 몇 시야?"), "");
    }

    #[test]
    fn queries_are_cut_into_pairs_unless_quoted_or_with_operators() {
        assert_eq!(cut_query("知识管理怎么做"), "知识 识管 管理 理怎 怎么 么做");
        assert_eq!(cut_query("iPhone手机壳 茶"), "iPhone 手机 机壳 茶");
        assert_eq!(
            cut_query("\"知识管理\" 旅行预算"),
            "\"知识管理\" 旅行 行预 预算"
        );
        assert_eq!(cut_query("猫怎么养"), "猫怎 怎么 么养 猫 养");
        assert_eq!(cut_query("机会"), "机会");
        assert_eq!(
            cut_query("旅行预算 -知识管理 'x' title:知识管理 旅行预算"),
            "旅行 行预 预算 -知识管理 'x' title:知识管理 旅行 行预 预算"
        );
        for query in [
            "旅行 -知识管理",
            "(-知识管理 旅行)",
            "-(知识管理 旅行预算)",
            "title:知识管理",
            "旅行 AND 知识管理",
            "'知识管理 旅行预算'",
        ] {
            assert_eq!(cut_query(query), query);
        }
    }

    #[test]
    fn overlapping_pairs_count_as_one_word() {
        let count = |text: &str| distinct_words(text, |word| Some(word.to_string())).len();
        assert_eq!(count("管理学"), 1);
        assert_eq!(count("知识管理"), 2);
        assert_eq!(count("プロジェクト管理"), 2);
        assert_eq!(count("프로젝트 관리"), 2);
        assert_eq!(count("plain words, plain"), 2);
    }
}
