//! RP-scene threshold probe (opt-in, offline, real model).
//!
//! Purpose: choose a retrieval threshold under the owner's rule —
//! "a wrong recall is worse than no recall" (precision over recall).
//!
//! Five RP genres, each with a small memory library. Every query is a
//! paraphrase of exactly one memory (positive), and every other memory in the
//! same library is a hard negative: same world, nearby topic, wrong referent.
//! We score every query x memory pair once, then sweep thresholds and report:
//!   - recall: positives admitted / all positives
//!   - false positives: wrong memories admitted / all wrong memories
//!
//! Run with:
//!   DIORAMA_BGE_SMALL_ZH_MODEL_DIR=/abs/path/models/bge_small_zh_v15
//!   DIORAMA_ONNXRUNTIME_DYLIB=/abs/path/libonnxruntime.so.1.21.0
//!   cargo test -p dio_retrieval --features semantic-onnx --test rp_threshold_probe -- --nocapture
//!
//! This is a measurement, not a quality gate: no adequacy assertion.

use dio_retrieval::embedding::real::OnnxE5SmallBackend;
use dio_retrieval::embedding::EmbeddingAdapter;
use dio_retrieval::semantic::cosine;

struct Scene {
    name: &'static str,
    docs: &'static [&'static str],
    /// (query, index of the correct doc in `docs`)
    queries: &'static [(&'static str, usize)],
}

static SCENES: &[Scene] = &[
    Scene {
        name: "中式玄幻",
        docs: &[
            "苏晚的母亲耳背，跟她说话要提高声音。",
            "剑修在人间长安的夜市买了一把青铜剑。",
            "旅人每逢雷雨都会心神不宁。",
            "妖族在渡口设了关卡，进出都要查令牌。",
            "那只猫最近在换毛，沙发上到处都是猫毛。",
        ],
        queries: &[
            ("苏晚娘亲听力不好，得大声讲", 0),
            ("打雷的时候那个旅人会很不安", 2),
            ("猫掉毛掉得满屋子都是", 4),
        ],
    },
    Scene {
        name: "西方中世纪",
        docs: &[
            "城堡的地窖里藏着一箱金币，钥匙在管事手里。",
            "骑士的战马左前蹄有伤，不能长途奔驰。",
            "领主规定每月初一在集市收税。",
            "修道院的钟楼每天黎明敲三下。",
            "那位女巫住在森林深处，用草药治病。",
        ],
        queries: &[
            ("马的左前脚受了伤跑不远", 1),
            ("收税的日子是每月第一天", 2),
            ("森林里那个用草药治病的妇人", 4),
        ],
    },
    Scene {
        name: "日漫",
        docs: &[
            "樱井的便当盒里总是放着梅子。",
            "社团教室的钢琴走音了，没人愿意修。",
            "隔壁班的金发学长每天在天台吃午饭。",
            "夏祭的烟花在河边放。",
            "那只三花猫常趴在社团教室窗台。",
        ],
        queries: &[
            ("便当里有酸酸的梅干", 0),
            ("天台上吃饭的那个金发前辈", 2),
            ("夏天的烟花大会在河岸边", 3),
        ],
    },
    Scene {
        name: "女频",
        docs: &[
            "沈小姐最怕苦味，喝咖啡要加两块糖。",
            "夫君送的那支玉簪断了，她收在匣子里。",
            "府里的嬷嬷说话总绕弯子。",
            "她随身带着母亲留下的香囊。",
            "宫宴上坐在右侧的是端王妃。",
        ],
        queries: &[
            ("她喝咖啡必须放两勺糖因为讨厌苦", 0),
            ("那个香袋是她娘亲留的纪念", 3),
            ("断掉的簪子被她收起来了", 1),
        ],
    },
    Scene {
        name: "视觉小说",
        docs: &[
            "雨天的放学路上，她没有带伞。",
            "天台栏杆上停着一只白鸽。",
            "便利店的关东煮总是煮得太烂。",
            "走廊尽头的告示栏贴着文化祭海报。",
            "他放在课桌里的耳机是白色的。",
        ],
        queries: &[
            ("下雨她忘了带伞走在回家的路上", 0),
            ("文化祭的海报贴在走廊尽头", 3),
            ("白色耳机搁在他的桌子里", 4),
        ],
    },
];

#[test]
fn probe_rp_thresholds() {
    if std::env::var("DIORAMA_BGE_SMALL_ZH_MODEL_DIR").is_err()
        || std::env::var("DIORAMA_ONNXRUNTIME_DYLIB").is_err()
    {
        println!("SKIP: model dir / runtime dylib not configured");
        return;
    }
    let backend = OnnxE5SmallBackend::shared_bge_from_env()
        .expect("bge backend must load with configured paths");

    // (scene, query index, is_positive, raw cosine) for every pair.
    let mut observations: Vec<(&str, usize, bool, f32)> = Vec::new();
    for scene in SCENES {
        let doc_vecs: Vec<_> = scene
            .docs
            .iter()
            .map(|d| backend.embed_documents(&[d]).expect("doc embeds").remove(0))
            .collect();
        for (qi, (q, correct)) in scene.queries.iter().enumerate() {
            let qv = backend.embed_query(q).expect("query embeds");
            for (di, dv) in doc_vecs.iter().enumerate() {
                let sim = cosine(&qv, dv).expect("cosine");
                observations.push((scene.name, qi, di == *correct, sim.value()));
            }
            // Per-query top-1, for a quick sanity check on ranking.
            let mut ranked: Vec<(usize, f32)> = doc_vecs
                .iter()
                .enumerate()
                .map(|(di, dv)| {
                    (
                        di,
                        cosine(&qv, dv).expect("cosine").value(),
                    )
                })
                .collect();
            ranked.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap());
            println!(
                "TOP1 scene={} q{} top={} score={:.4} correct={}",
                scene.name,
                qi,
                ranked[0].0,
                ranked[0].1,
                ranked[0].0 == *correct
            );
        }
    }

    let positives: Vec<f32> = observations
        .iter()
        .filter(|o| o.2)
        .map(|o| o.3)
        .collect();
    let negatives: Vec<f32> = observations
        .iter()
        .filter(|o| !o.2)
        .map(|o| o.3)
        .collect();

    println!(
        "SUMMARY positives={} negatives={} pos_min={:.4} pos_max={:.4} neg_min={:.4} neg_max={:.4}",
        positives.len(),
        negatives.len(),
        positives.iter().cloned().fold(f32::INFINITY, f32::min),
        positives.iter().cloned().fold(f32::NEG_INFINITY, f32::max),
        negatives.iter().cloned().fold(f32::INFINITY, f32::min),
        negatives.iter().cloned().fold(f32::NEG_INFINITY, f32::max),
    );

    // Sweep both raw cosine and squared cosine, so the owner's "squaring
    // widens the separation" claim is measured rather than assumed.
    for squared in [false, true] {
        println!("SWEEP transform={}", if squared { "squared" } else { "raw" });
        for threshold in [0.30f32, 0.35, 0.40, 0.45, 0.50, 0.55, 0.60, 0.65, 0.70, 0.75] {
            let admitted_pos = positives
                .iter()
                .filter(|s| {
                    let v = **s;
                    (if squared { v * v } else { v }) >= threshold
                })
                .count();
            let admitted_neg = negatives
                .iter()
                .filter(|s| {
                    let v = **s;
                    (if squared { v * v } else { v }) >= threshold
                })
                .count();
            println!(
                "THRESH t={:.2} recall={}/{} fp={}/{}",
                threshold,
                admitted_pos,
                positives.len(),
                admitted_neg,
                negatives.len()
            );
        }
    }

    // Detailed per-positive score, to see which paraphrases are borderline.
    for o in observations.iter().filter(|o| o.2) {
        println!(
            "POS scene={} q{} score={:.4} squared={:.4}",
            o.0,
            o.1,
            o.3,
            o.3 * o.3
        );
    }
}
