//! 实时数据抓取（对齐 Node `ai/market.ts`）：行情（新浪财经 GBK）+ 天气（中国天气网）。
//! 定时消息 realtime 模式的"真实数据"注入——模型只组织语言，不编数字。
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct MarketQuote {
    pub key: String,
    pub name: String,
    pub line: String,
}

/// 可查询渠道目录（system prompt 里声明能力边界）。
pub const DATA_SOURCE_CATALOG: &str = "可查询的实时数据渠道（系统已自动抓取，本次抓到的真实数据附在消息末尾；你无需也不应自行联网）：\n1. 股票指数：上证指数、深证成指、创业板指、科创50、沪深300、恒生指数、纳斯达克、道琼斯、标普500\n2. 贵金属与商品：国际金价（美元/盎司）、国内金价（元/克）、国际银价、WTI原油、布伦特原油\n3. 汇率：美元/人民币\n4. 天气：国内主要城市实况（当前温度、湿度、空气质量、天气现象、当日高低温/风力）；描述里写城市名即可指定，未写城市默认杭州\n规则：描述里提到上述类别但下方数据块没有对应数据时，写\"暂未获取到该实时数据\"，绝不编造具体数字；未列入的类别（如个股行情、赛事比分等）一律不编数字。";

const INDEX_ALIASES: &[(&[&str], &str, &str)] = &[
    (&["上证指数", "上证", "沪指", "大盘指数"], "s_sh000001", "上证指数"),
    (&["深证成指", "深证", "深成指"], "s_sz399001", "深证成指"),
    (&["创业板", "创业板指"], "s_sz399006", "创业板指"),
    (&["科创50", "科创板"], "s_sh000688", "科创50"),
    (&["沪深300"], "s_sh000300", "沪深300"),
    (&["恒生指数", "恒指", "港股指数"], "s_rt_hkHSI", "恒生指数"),
    (&["纳斯达克", "纳指"], "s_usIXIC", "纳斯达克"),
    (&["道琼斯", "道指"], "s_usDJI", "道琼斯"),
    (&["标普500", "标普"], "s_usINX", "标普500"),
];

const COMMODITY_ALIASES: &[(&[&str], &str, &str, &str)] = &[
    (&["国际金价", "纽约黄金", "伦敦金", "国际黄金", "现货黄金", "黄金价格", "金价"], "hf_GC", "纽约黄金", "美元/盎司"),
    (&["国际银价", "纽约白银", "伦敦银", "白银价格", "银价"], "hf_SI", "纽约白银", "美元/盎司"),
    // "金价/黄金" 等泛词同时命中两组：国际（美元/盎司）+ 国内（元/克）都给真实数据，杜绝模型自行换算
    (&["国内金价", "上海金", "黄金延期", "沪金", "au9999", "黄金现货", "金价", "黄金价格", "黄金"], "gds_AUTD", "上海黄金延期", "元/克"),
    (&["原油", "wti", "美原油"], "hf_CL", "WTI原油", "美元/桶"),
    (&["布伦特"], "hf_OIL", "布伦特原油", "美元/桶"),
];

const FX_ALIASES: &[(&[&str], &str, &str)] = &[
    (&["美元汇率", "美元人民币", "人民币汇率", "汇率", "usd"], "fx_susdcny", "美元/人民币"),
];

const WEATHER_KEYS: &[&str] = &[
    "天气", "气温", "温度", "冷暖", "冷不冷", "热不热", "下雨", "雨天", "晴天", "天气预报", "穿衣", "湿度", "空气",
];

const CITY_CODES: &[(&str, &str)] = &[
    ("杭州", "101210101"),
    ("北京", "101010100"),
    ("上海", "101020100"),
    ("广州", "101280101"),
    ("深圳", "101280601"),
    ("南京", "101190101"),
    ("苏州", "101190401"),
    ("成都", "101270101"),
    ("重庆", "101040100"),
    ("武汉", "101200101"),
    ("西安", "101110101"),
    ("天津", "101030100"),
    ("长沙", "101250101"),
    ("郑州", "101180101"),
    ("青岛", "101120201"),
    ("济南", "101120101"),
    ("合肥", "101220101"),
    ("福州", "101230101"),
    ("厦门", "101230201"),
    ("宁波", "101210401"),
    ("无锡", "101190201"),
    ("温州", "101210701"),
    ("昆明", "101290101"),
    ("大连", "101070201"),
    ("沈阳", "101070101"),
    ("哈尔滨", "101050101"),
    ("长春", "101060101"),
    ("石家庄", "101090101"),
    ("太原", "101100101"),
    ("南昌", "101240101"),
    ("贵阳", "101260101"),
    ("南宁", "101300101"),
    ("海口", "101310101"),
    ("三亚", "101310201"),
    ("兰州", "101160101"),
    ("银川", "101170101"),
    ("西宁", "101150101"),
    ("呼和浩特", "101080101"),
    ("乌鲁木齐", "101130101"),
    ("拉萨", "101140101"),
    ("珠海", "101280701"),
    ("东莞", "101281601"),
    ("佛山", "101280800"),
    ("香港", "101320101"),
];

fn includes_any(text: &str, keys: &[&str]) -> bool {
    keys.iter().any(|k| text.contains(k))
}

async fn http_get(url: &str, headers: &[(&str, &str)], timeout_secs: u64) -> Result<Vec<u8>, String> {
    let cli = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(timeout_secs))
        .build()
        .map_err(|e| format!("{e}"))?;
    let mut req = cli.get(url);
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    let res = req.send().await.map_err(|e| format!("{e}"))?;
    if !res.status().is_success() {
        return Err(format!("HTTP {}", res.status().as_u16()));
    }
    Ok(res.bytes().await.map_err(|e| format!("{e}"))?.to_vec())
}

/// 天气：识别城市（描述里出现的第一个已知城市），默认杭州；失败静默 None（绝不阻塞发送）。
async fn fetch_weather(note: &str) -> Option<MarketQuote> {
    let text = note.to_lowercase();
    let lower_keys: Vec<&str> = WEATHER_KEYS.iter().map(|k| *k).collect();
    if !includes_any(&text, &lower_keys) {
        return None;
    }
    // 已知城市按描述里出现者取（城市名按序匹配，杭州市→杭州 亦可命中）
    let city = CITY_CODES.iter().find(|(name, _)| text.contains(&name.to_lowercase())).unwrap_or(&CITY_CODES[0]);
    let url = format!("http://t.weather.sojson.com/api/weather/city/{}", city.1);
    let body = http_get(&url, &[("User-Agent", "Mozilla/5.0")], 8).await.ok()?;
    let j: serde_json::Value = serde_json::from_slice(&body).ok()?;
    if j.get("status").and_then(|v| v.as_i64()) != Some(200) {
        return None;
    }
    let data = j.get("data")?;
    let name = j
        .pointer("/cityInfo/city")
        .and_then(|v| v.as_str())
        .unwrap_or(city.0)
        .to_string();
    let forecast = data.get("forecast").and_then(|f| f.as_array()).and_then(|a| a.first());
    let f = |v: Option<&str>| v.unwrap_or("").trim().to_string();
    let hi = f(forecast.and_then(|x| x.get("high")).and_then(|v| v.as_str())).replace("高温", "").trim().to_string();
    let lo = f(forecast.and_then(|x| x.get("low")).and_then(|v| v.as_str())).replace("低温", "").trim().to_string();
    let mut parts: Vec<String> = Vec::new();
    if let Some(t) = forecast.and_then(|x| x.get("type")).and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
        parts.push(t.to_string());
    }
    if let Some(w) = data
        .get("wendu")
        .and_then(|v| v.as_str().map(|s| s.to_string()).or_else(|| v.as_f64().map(|x| x.to_string())))
        .filter(|s| !s.is_empty())
    {
        parts.push(format!("当前 {w}℃"));
    }
    if let Some(sh) = data.get("shidu").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
        parts.push(format!("湿度 {sh}"));
    }
    if let Some(q) = data.get("quality").and_then(|v| v.as_str()).filter(|s| !s.is_empty() && *s != "暂无") {
        parts.push(format!("空气{q}"));
    }
    if !lo.is_empty() || !hi.is_empty() {
        let sep = if !lo.is_empty() && !hi.is_empty() { "~" } else { "" };
        parts.push(format!("今日 {lo}{sep}{hi}"));
    }
    if let (Some(fx), Some(fl)) = (
        forecast.and_then(|x| x.get("fx")).and_then(|v| v.as_str()),
        forecast.and_then(|x| x.get("fl")).and_then(|v| v.as_str()),
    ) {
        parts.push(format!("{fx} {fl}"));
    }
    let time = if let (Some(d), Some(t)) = (j.get("date").and_then(|v| v.as_str()), j.get("time").and_then(|v| v.as_str())) {
        if !t.is_empty() {
            format!("（{d} {t}）")
        } else {
            String::new()
        }
    } else {
        String::new()
    };
    if parts.is_empty() {
        return None;
    }
    Some(MarketQuote { key: "weather".into(), name: name.clone(), line: format!("{name}天气：{}{time}", parts.join("，")) })
}

/// 行情（新浪）：GBK 解码；8s 超时；失败静默 []（行情问题绝不阻塞发送）。
async fn fetch_quotes(note: &str) -> Vec<MarketQuote> {
    let text = note.to_lowercase();
    let mut wanted: Vec<(&str, &str, &str)> = Vec::new(); // (code, label, kind)
    for (keys, code, label) in INDEX_ALIASES {
        if includes_any(&text, keys) {
            wanted.push((code, label, "index"));
        }
    }
    for (keys, code, label, _unit) in COMMODITY_ALIASES {
        if includes_any(&text, keys) {
            wanted.push((code, label, "hf"));
        }
    }
    for (keys, code, label) in FX_ALIASES {
        if includes_any(&text, keys) {
            wanted.push((code, label, "fx"));
        }
    }
    if wanted.is_empty() {
        return Vec::new();
    }
    // 去重（"金价"与"黄金价格"可能命中同一目标）
    let mut seen = std::collections::HashSet::new();
    wanted.retain(|(c, _, _)| seen.insert(c.to_string()));
    let url = format!("https://hq.sinajs.cn/list={}", wanted.iter().map(|(c, _, _)| *c).collect::<Vec<_>>().join(","));
    let raw_bytes = match http_get(&url, &[("Referer", "https://finance.sina.com.cn"), ("User-Agent", "Mozilla/5.0")], 8).await {
        Ok(b) => b,
        Err(_) => return Vec::new(),
    };
    // 新浪返回 GBK
    let (raw, _, _) = encoding_rs::GBK.decode(&raw_bytes);

    let mut quotes = Vec::new();
    for (code, label, kind) in &wanted {
        let needle = format!("hq_str_{code}=\"");
        let Some(start) = raw.find(&needle) else { continue };
        let start = start + needle.len();
        let Some(end) = raw[start..].find('"') else { continue };
        let payload = &raw[start..start + end];
        if payload.is_empty() {
            continue;
        }
        let f: Vec<&str> = payload.split(',').collect();
        let line = match *kind {
            "index" if f.len() >= 4 => {
                let chg: f64 = f[2].parse().unwrap_or(0.0);
                let pct: f64 = f[3].parse().unwrap_or(0.0);
                let dir = if chg >= 0.0 { "涨" } else { "跌" };
                format!("{label}：{} 点，{dir} {:.2} 点（{dir}幅 {:.2}%）", f[1], chg.abs(), pct.abs())
            }
            "hf" if f.len() >= 9 => {
                let price: f64 = f[0].parse().unwrap_or(0.0);
                let prev: f64 = f[7].parse().unwrap_or(0.0);
                let chg = if prev > 0.0 { (price - prev) / prev * 100.0 } else { 0.0 };
                let dir = if chg >= 0.0 { "涨" } else { "跌" };
                let unit = COMMODITY_ALIASES.iter().find(|(_, c, _, _)| c == code).map(|(_, _, _, u)| *u).unwrap_or("");
                format!("{label}：{} {unit}，较昨收{dir} {:.2}%（{} {}）", f[0], chg.abs(), f.get(12).copied().unwrap_or(""), f.get(6).copied().unwrap_or(""))
            }
            "fx" if f.len() >= 2 => format!("{label}：{}", f[1]),
            _ => String::new(),
        };
        if !line.is_empty() {
            quotes.push(MarketQuote { key: code.to_string(), name: label.to_string(), line });
        }
    }
    quotes
}

/// 统一入口：按描述抓全部可查渠道（行情+天气），并发，失败互不阻塞。
pub async fn fetch_realtime_data(note: &str) -> Vec<MarketQuote> {
    let (quotes, weather) = tokio::join!(fetch_quotes(note), fetch_weather(note));
    match weather {
        Some(w) => {
            let mut v = quotes;
            v.push(w);
            v
        }
        None => quotes,
    }
}

/// 组装 prompt 数据块（无命中返回空串）。
pub fn format_realtime_context(quotes: &[MarketQuote]) -> String {
    if quotes.is_empty() {
        return String::new();
    }
    let now = crate::zwtime::now();
    let stamp = now.format("%Y-%m-%d %H:%M").to_string();
    let rows: Vec<String> = quotes.iter().map(|q| format!("- {}", q.line)).collect();
    format!(
        "【实时数据（服务端于 {stamp} 抓取，模型生成时必须使用下列真实数字，禁止自行编造、推算或引用记忆中的旧数据）】\n{}\n【要求】涉及上述数据时，数字必须与这里一致；未列出的标的/数据不要编造具体数字，可写\"暂未获取到实时数据\"。",
        rows.join("\n")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alias_matching() {
        assert!(includes_any("报一下上证指数和大盘", &["上证指数", "上证"]));
        assert!(!includes_any("今天心情不错", &["天气", "温度"]));
    }

    #[test]
    fn city_defaults_to_hangzhou() {
        // 描述含天气关键词但无城市 → 默认杭州（fetch_weather 网络失败时返回 None，此处只验目录）
        assert!(CITY_CODES.iter().any(|(n, _)| *n == "杭州"));
    }

    #[test]
    fn context_format() {
        let q = vec![MarketQuote { key: "k".into(), name: "上证指数".into(), line: "上证指数：3000 点".into() }];
        let ctx = format_realtime_context(&q);
        assert!(ctx.contains("【实时数据"));
        assert!(ctx.contains("上证指数：3000 点"));
        assert_eq!(format_realtime_context(&[]), "");
    }
}
