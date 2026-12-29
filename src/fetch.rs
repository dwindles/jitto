//! Model downloads. Every file is pinned to one exact version and checked against its checksum.
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::Path;
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use futures_util::StreamExt;
use tokio_util::sync::CancellationToken;

pub struct Offer {
    pub id: &'static str,
    pub name: &'static str,
    pub about: &'static str,
    /// Its habit of refusing was taken out.
    pub abliterated: bool,
    pub repo: &'static str,
    pub version: &'static str,
    pub files: &'static [(&'static str, u64, &'static str)],
}

/// Best first. MIT or Apache 2.0, except Qwen3.8 Flash Next, which has Qwen's community licence.
pub const OFFERS: &[Offer] = &[
    Offer { id: "deepseek-v4.1-flash-q2", name: "DeepSeek V4.1 Flash, large", about: "The strongest one here.", abliterated: true, repo: "AtomicChat/DeepSeek-V4.1-Flash-1214-Uncensored-GSQ-RCO-GGUF", version: "53e778ae999a352cb352fb1fc05d72d4a47d4abe", files: &[
        ("DeepSeek-V4.1-Flash-1214-GSQ-RCO-Q2_K-Fast-00001-of-00007.gguf", 5779232, "ae90552d2c00f310c0488c5fb4dc6819c1773b27c51b0fe40c9bf9ccec58b41c"),
        ("DeepSeek-V4.1-Flash-1214-GSQ-RCO-Q2_K-Fast-00002-of-00007.gguf", 455086304, "88b0e2a33ccf45dc836aeeba101f00b66af255c675dcece7e72c59fad96d0c84"),
        ("DeepSeek-V4.1-Flash-1214-GSQ-RCO-Q2_K-Fast-00003-of-00007.gguf", 110595290592, "b3540b5769fe93263ecaad4d231cfc66cc68bc777b9f333193ba228578530b93"),
        ("DeepSeek-V4.1-Flash-1214-GSQ-RCO-Q2_K-Fast-00004-of-00007.gguf", 48968643904, "215d0a7dae6c7b23c65f34e57a9a931a40621eb466936c13bf5ad5df1a6b4c6f"),
        ("DeepSeek-V4.1-Flash-1214-GSQ-RCO-Q2_K-Fast-00005-of-00007.gguf", 48874817440, "27741c24e91591ed201affdede433ed9183a9cd0f62c0afd8e7c99acce370f8f"),
        ("DeepSeek-V4.1-Flash-1214-GSQ-RCO-Q2_K-Fast-00006-of-00007.gguf", 48209663168, "700221b44746a0ab7c95b4d3f8c8f7b0e5a1b40fe4bdfa434a40bbe39d25feb0"),
        ("DeepSeek-V4.1-Flash-1214-GSQ-RCO-Q2_K-Fast-00007-of-00007.gguf", 46594336416, "fc1c5a98e17d045da8035c3be72424f8dce8d22fc9d205f1ace8f23170e67654")] },
    Offer { id: "deepseek-v4.1-flash-q2-small", name: "DeepSeek V4.1 Flash", about: "The same model packed tighter, so a bit less sharp.", abliterated: true, repo: "AtomicChat/DeepSeek-V4.1-Flash-1214-Uncensored-GSQ-RCO-GGUF", version: "53e778ae999a352cb352fb1fc05d72d4a47d4abe", files: &[
        ("DeepSeek-V4.1-Flash-1214-GSQ-RCO-IQ2_XXS-Engram-Q3_K-00001-of-00007.gguf", 5779232, "6dc8ea53ac8d2a3db43aee954b80b13f6e43c3cc2ed6f33d0bdf8fad1c7f8fff"),
        ("DeepSeek-V4.1-Flash-1214-GSQ-RCO-IQ2_XXS-Engram-Q3_K-00002-of-00007.gguf", 455086304, "88b0e2a33ccf45dc836aeeba101f00b66af255c675dcece7e72c59fad96d0c84"),
        ("DeepSeek-V4.1-Flash-1214-GSQ-RCO-IQ2_XXS-Engram-Q3_K-00003-of-00007.gguf", 84482513692, "c54e1f6e0b73d74535f59659674de9b6b142611fa8e1d28189b5c1d925c96f6b"),
        ("DeepSeek-V4.1-Flash-1214-GSQ-RCO-IQ2_XXS-Engram-Q3_K-00004-of-00007.gguf", 37857465952, "39ce17dfcb4b96aa4d7cc4d46fd5f8d42545f154943b234008bb1589006746c2"),
        ("DeepSeek-V4.1-Flash-1214-GSQ-RCO-IQ2_XXS-Engram-Q3_K-00005-of-00007.gguf", 37282531776, "4ea768091908ab3cd2109fb72da2a551401ad1560dd4bfce8b5ed41beaef1346"),
        ("DeepSeek-V4.1-Flash-1214-GSQ-RCO-IQ2_XXS-Engram-Q3_K-00006-of-00007.gguf", 36755743168, "c1d54cb8c09d764cd831525adc0e3511c79c3cc2f0e181a1ad2cb1849cfcd6fa"),
        ("DeepSeek-V4.1-Flash-1214-GSQ-RCO-IQ2_XXS-Engram-Q3_K-00007-of-00007.gguf", 26039645760, "36fc2ac30d44eee1025c250cd19218ffeaf12418dd17d5704fe05ff27bf70acd")] },
    Offer { id: "glm-5.3-flash-q3", name: "GLM 5.3 Flash", about: "A big step up from Qwen4 35B.", abliterated: true, repo: "huihui-ai/Huihui-GLM-5.3-Flash-abliterated-GGUF", version: "c43a994637c10f5c376b7a471b3afc7663f80b9b", files: &[
        ("UD-Q3_K_XL/GLM-5.3-Flash-UD-Q3_K_XL-00001-of-00004.gguf", 9430112, "1d8240406d3371157c04846efbdce830a303861b8fab99905f77498392052c33"),
        ("UD-Q3_K_XL/GLM-5.3-Flash-UD-Q3_K_XL-00002-of-00004.gguf", 49609243680, "3f1c3107fc07bb4dddb42dff048f4ed26e843a0aa799fb8f1c321160421e46de"),
        ("UD-Q3_K_XL/GLM-5.3-Flash-UD-Q3_K_XL-00003-of-00004.gguf", 49623486144, "eb490d5e6f17b639b3bdd9472cdda213cd124fbe908bafebe85fd7a09bfb725d"),
        ("UD-Q3_K_XL/GLM-5.3-Flash-UD-Q3_K_XL-00004-of-00004.gguf", 48293762624, "9ca01847fbfd16adb19977652b531327950d018ff59ed4f77f60852d52284d8c")] },
    Offer { id: "qwen3.8-flash-next-q3", name: "Qwen3.8 Flash Next", about: "A step up from Qwen4 35B. Its licence has limits for companies that sell access to models.", abliterated: true, repo: "SC117/Qwen3.8-Flash-Next-GSQ-RCO-abliterated-GGUF", version: "ce215a14b122365549de2d69c5ea480ff32233d6", files: &[
        ("IQ3_S/Qwen3.8-Flash-Next-GSQ-RCO-abliterated-IQ3_S-00001-of-00002.gguf", 55063448064, "40f369eca301ec6ea318dbb671b3132c26a2f0b89aa5458a7051b33215ee296c"),
        ("IQ3_S/Qwen3.8-Flash-Next-GSQ-RCO-abliterated-IQ3_S-00002-of-00002.gguf", 28800138432, "316b46f3a2dbd68c900f43136ab9449f9dcc3725dfd8c794847c204bc161e113")] },
    Offer { id: "qwen4-35b-abliterated-q6", name: "Qwen4 35B, extra large", about: "Qwen4 35B at its sharpest.", abliterated: true, repo: "SC117/Qwen4-35B-A3B-abliterated-UD-GGUF", version: "bcecd41730a26cb047d276ed1597d60eeeff0214", files: &[
        ("UD-Q6_K/Qwen4-35B-A3B-abliterated-UD-Q6_K-00001-of-00002.gguf", 29186981984, "4e6dd4899a0a0910671c4699f995e6905da4f120a52f4d4bb06fd37ecd85ab00"),
        ("UD-Q6_K/Qwen4-35B-A3B-abliterated-UD-Q6_K-00002-of-00002.gguf", 21760487616, "537fac733dd303202d4d13e517fd27eb0726b4e6452a45ae6540fa5db067ba0e")] },
    Offer { id: "qwen4-35b-abliterated-q4", name: "Qwen4 35B, large", about: "A bit sharper than the normal size.", abliterated: true, repo: "SC117/Qwen4-35B-A3B-abliterated-UD-GGUF", version: "bcecd41730a26cb047d276ed1597d60eeeff0214", files: &[
        ("UD-Q4_K_M/Qwen4-35B-A3B-abliterated-UD-Q4_K_M-00001-of-00002.gguf", 23664328800, "93808e18f16e4b34ed3a40d016f1eaa4464e520ccc4b247cba1d842d71137f4a"),
        ("UD-Q4_K_M/Qwen4-35B-A3B-abliterated-UD-Q4_K_M-00002-of-00002.gguf", 11520258240, "419b93856e79a6f2338160d98d3b6b75042c57786af92c3010405b7b808dc4b4")] },
    Offer { id: "qwen4-35b-q4", name: "Qwen4 35B, large (official)", about: "As its makers released it.", abliterated: false, repo: "unsloth/Qwen4-35B-A3B-GGUF", version: "b068eeccbecff93347583944ec4d42bca763b8ce", files: &[
        ("UD-Q4_K_M/Qwen4-35B-A3B-UD-Q4_K_M-00001-of-00002.gguf", 23664328800, "d37d19099ff3c2eebc58c0bea9e0919fb4a1a4697d61e6081660762489b5f433"),
        ("UD-Q4_K_M/Qwen4-35B-A3B-UD-Q4_K_M-00002-of-00002.gguf", 11520258240, "419b93856e79a6f2338160d98d3b6b75042c57786af92c3010405b7b808dc4b4")] },
    Offer { id: "qwen4-35b-abliterated-q3", name: "Qwen4 35B", about: "The smallest one that handles real coding jobs.", abliterated: true, repo: "SC117/Qwen4-35B-A3B-abliterated-UD-GGUF", version: "bcecd41730a26cb047d276ed1597d60eeeff0214", files: &[
        ("UD-IQ3_S/Qwen4-35B-A3B-abliterated-UD-IQ3_S-00001-of-00002.gguf", 18365120608, "9b9e23f739b9f39aa04d3552e0e7d28eb6b7a422e299572fc2a81bd993af4029"),
        ("UD-IQ3_S/Qwen4-35B-A3B-abliterated-UD-IQ3_S-00002-of-00002.gguf", 11520258240, "419b93856e79a6f2338160d98d3b6b75042c57786af92c3010405b7b808dc4b4")] },
    Offer { id: "qwen4-35b-q3", name: "Qwen4 35B (official)", about: "As its makers released it.", abliterated: false, repo: "unsloth/Qwen4-35B-A3B-GGUF", version: "b068eeccbecff93347583944ec4d42bca763b8ce", files: &[
        ("UD-IQ3_S/Qwen4-35B-A3B-UD-IQ3_S-00001-of-00002.gguf", 18365120608, "2a4b83f05d1f335012f9dc1368c8ddfc7ab409d4a00361c6fe8931e075be80bf"),
        ("UD-IQ3_S/Qwen4-35B-A3B-UD-IQ3_S-00002-of-00002.gguf", 11520258240, "419b93856e79a6f2338160d98d3b6b75042c57786af92c3010405b7b808dc4b4")] },
    Offer { id: "qwen3.5-9b-abliterated", name: "Qwen3.5 9B", about: "Good at small jobs in one or two files.", abliterated: true, repo: "mradermacher/Huihui-Qwen3.5-9B-abliterated-GGUF", version: "419ca34f424adbd9276c09e0271cb6b718e8da1d", files: &[
        ("Huihui-Qwen3.5-9B-abliterated.Q4_K_M.gguf", 5627045248, "ea1858ef4dc4b648b8dbb44612962a0333e945060dd0545ac0f28d7c4416e4b3")] },
    Offer { id: "qwen3.5-9b", name: "Qwen3.5 9B (official)", about: "Good at small jobs in one or two files.", abliterated: false, repo: "unsloth/Qwen3.5-9B-GGUF", version: "3885219b6810b007914f3a7950a8d1b469d598a5", files: &[
        ("Qwen3.5-9B-Q4_K_M.gguf", 5680522464, "03b74727a860a56338e042c4420bb3f04b2fec5734175f4cb9fa853daf52b7e8")] },
    Offer { id: "qwen3.5-4b-abliterated", name: "Qwen3.5 4B", about: "For older PCs. Fine for questions, shaky at big changes.", abliterated: true, repo: "mradermacher/Huihui-Qwen3.5-4B-abliterated-GGUF", version: "9d3aebb998fcf084086a3d1c60c31035fcfbf8e1", files: &[
        ("Huihui-Qwen3.5-4B-abliterated.Q4_K_M.gguf", 2707514688, "423f10b6ec2d99c3378143d7cd3b80eb4887b3ed92103103ac59173b404f4f7c")] },
    Offer { id: "qwen3.5-4b", name: "Qwen3.5 4B (official)", about: "For older PCs. Fine for questions, shaky at big changes.", abliterated: false, repo: "unsloth/Qwen3.5-4B-GGUF", version: "e87f176479d0855a907a41277aca2f8ee7a09523", files: &[
        ("Qwen3.5-4B-Q4_K_M.gguf", 2740937888, "00fe7986ff5f6b463e62455821146049db6f9313603938a70800d1fb69ef11a4")] },
];

impl Offer {
    pub fn bytes(&self) -> u64 { self.files.iter().map(|f| f.1).sum() }
    /// Memory it takes to run, in GB: the model, room to work in, and Windows itself.
    pub fn needs(&self) -> f64 { self.bytes() as f64 / 1073741824.0 * 1.1 + 4.5 }
    /// The name it has in the model list once it is here.
    pub fn model(&self) -> String {
        let f = self.files[0].0.rsplit('/').next().unwrap_or("").trim_end_matches(".gguf");
        f.split("-00001-of-").next().unwrap_or(f).into()
    }
}

/// What a PC can use. The engine splits a model between the graphics card and normal memory, so both count.
pub struct Pc { pub ram: f64, pub vram: f64, pub free: u64 }

/// `kind` is "abliterated", "official", or anything else for both. `have` are the models already here, which need no more space.
pub fn list(pc: &Pc, kind: &str, have: &[String]) -> Value {
    // The screen and other programs use some of the card too.
    let memory = pc.ram + (pc.vram - 1.0).max(0.0);
    let mut best = true;
    OFFERS.iter().filter(|o| match kind { "abliterated" => o.abliterated, "official" => !o.abliterated, _ => true }).map(|o| {
        let runs = memory >= o.needs();
        let room = have.contains(&o.model()) || pc.free > o.bytes() + 1_000_000_000;
        let first = runs && room && std::mem::take(&mut best);
        json!({"id": o.id, "name": o.name, "about": o.about, "abliterated": o.abliterated, "bytes": o.bytes(), "needs": o.needs().ceil(), "runs": runs, "room": room, "best": first, "from": o.repo.split('/').next(), "model": o.model()})
    }).collect()
}

/// For the internet, so unlike the one for local servers it follows the system's proxy.
pub fn web() -> &'static reqwest::Client {
    static C: OnceLock<reqwest::Client> = OnceLock::new();
    C.get_or_init(|| reqwest::Client::builder().user_agent("jitto").connect_timeout(Duration::from_secs(20)).read_timeout(Duration::from_secs(60)).build().expect("web client"))
}

pub async fn get(o: &Offer, dir: &Path, stop: &CancellationToken, say: impl Fn(u64, u64, &str)) -> Result<(), String> {
    let to = dir.join(o.id);
    std::fs::create_dir_all(&to).map_err(|e| format!("Couldn't make the folder {}: {e}", to.display()))?;
    let total = o.bytes();
    let part = |n: &str| to.join(format!("{n}.part"));
    let name = |p: &'static str| p.rsplit('/').next().unwrap_or(p);
    let have: u64 = o.files.iter().map(|f| to.join(name(f.0)).metadata().or(part(name(f.0)).metadata()).map_or(0, |m| m.len())).sum();
    let want = total.saturating_sub(have) + 1_000_000_000;
    if crate::engine::disk_free(&to) < want {
        return Err(format!("Not enough room. It needs {:.0} GB free on that drive.", want as f64 / 1e9));
    }
    let mut before = 0;
    for &(path, size, sha) in o.files {
        let (done, tmp) = (to.join(name(path)), part(name(path)));
        if !done.is_file() {
            pull(&format!("https://huggingface.co/{}/resolve/{}/{path}", o.repo, o.version), &tmp, size, stop, |n| say(before + n, total, "down")).await?;
            say(before + size, total, "check");
            let (t, s) = (tmp.clone(), stop.clone());
            let got = tokio::task::spawn_blocking(move || sum(&t, &s)).await.map_err(|e| e.to_string())??;
            if got != sha {
                let _ = std::fs::remove_file(&tmp);
                return Err("The download came out damaged, so it was thrown away. Try again.".into());
            }
            std::fs::rename(&tmp, &done).map_err(|e| e.to_string())?;
        }
        before += size;
    }
    Ok(())
}

fn sum(p: &Path, stop: &CancellationToken) -> Result<String, String> {
    let mut f = std::fs::File::open(p).map_err(|e| e.to_string())?;
    let (mut h, mut b) = (Sha256::new(), vec![0u8; 4 << 20]);
    loop {
        if stop.is_cancelled() {
            return Err(String::new());
        }
        match f.read(&mut b).map_err(|e| e.to_string())? {
            0 => return Ok(h.finalize().iter().map(|x| format!("{x:02x}")).collect()),
            n => h.update(&b[..n]),
        }
    }
}

/// Carries on from where an earlier try stopped. An empty error means the person stopped it.
pub async fn pull(url: &str, tmp: &Path, size: u64, stop: &CancellationToken, say: impl Fn(u64)) -> Result<(), String> {
    let mut last = String::new();
    let mut tries = 0;
    while tries < 6 {
        let mut at = tmp.metadata().map_or(0, |m| m.len());
        if at > size {
            let _ = std::fs::remove_file(tmp);
            at = 0;
        }
        if at == size {
            return Ok(());
        }
        let r = async {
            let r = web().get(url).header("range", format!("bytes={at}-")).send().await.map_err(|e| e.to_string())?;
            if !r.status().is_success() {
                return Err(format!("the site answered {}", r.status()));
            }
            let resumed = r.status().as_u16() == 206;
            let mut f = std::fs::OpenOptions::new().create(true).write(true).append(resumed).truncate(!resumed).open(tmp).map_err(|e| e.to_string())?;
            let (mut n, mut body, mut told) = (if resumed { at } else { 0 }, r.bytes_stream(), Instant::now());
            while let Some(c) = body.next().await {
                let c = c.map_err(|e| e.to_string())?;
                f.write_all(&c).map_err(|e| e.to_string())?;
                n += c.len() as u64;
                if told.elapsed() > Duration::from_millis(500) {
                    told = Instant::now();
                    say(n);
                }
            }
            Ok(n)
        };
        let r = tokio::select! { _ = stop.cancelled() => return Err(String::new()), r = r => r };
        match r {
            Ok(n) if n == size => return Ok(()),
            Ok(_) => last = "the connection closed early".into(),
            Err(e) => last = e,
        }
        // Only count tries that got nowhere, so a shaky connection still gets there.
        tries = if tmp.metadata().map_or(0, |m| m.len()) > at { 1 } else { tries + 1 };
        tokio::select! { _ = stop.cancelled() => return Err(String::new()), _ = tokio::time::sleep(Duration::from_secs(3)) => {} }
    }
    Err(format!("The download stopped: {last}. What it has so far is kept, so you can carry on later."))
}
