use eframe::egui::Color32;

#[derive(Clone, Debug)]
pub struct TextRun {
    pub text: String,
    pub color: Color32,
    pub font_size: f32,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub url: Option<String>,
}

#[derive(Clone, Debug)]
pub struct Block {
    pub text: String,
    pub runs: Vec<TextRun>,
    pub url: Option<String>,
    pub color: Color32,
    pub background: Option<Color32>,
    pub font_size: f32,
    pub bold: bool,
    pub italic: bool,
    pub margin_top: f32,
    pub margin_bottom: f32,
}

impl Block {
    pub fn text(text: &str, tag: &str) -> Self {
        let (font_size, margin_top, margin_bottom) = match tag {
            "h1" => (32.0, 18.0, 12.0),
            "h2" => (26.0, 16.0, 10.0),
            "h3" => (21.0, 14.0, 8.0),
            "h4" | "h5" | "h6" => (18.0, 12.0, 8.0),
            "pre" => (14.0, 8.0, 8.0),
            "li" => (16.0, 2.0, 4.0),
            "p" | "blockquote" => (16.0, 4.0, 10.0),
            _ => (16.0, 4.0, 6.0),
        };
        let color = Color32::from_rgb(35, 35, 38);
        let bold = matches!(tag, "h1" | "h2" | "h3" | "h4" | "h5" | "h6");
        let mut block = Self {
            text: text.to_owned(),
            runs: Vec::new(),
            url: None,
            color,
            background: None,
            font_size,
            bold,
            italic: false,
            margin_top,
            margin_bottom,
        };
        block.runs.push(TextRun {
            text: text.to_owned(),
            color,
            font_size,
            bold,
            italic: false,
            underline: false,
            url: None,
        });
        block
    }
}

#[derive(Default, Debug)]
pub struct Document {
    pub title: String,
    pub blocks: Vec<Block>,
}

#[derive(Default, Clone)]
struct Style {
    color: Option<Color32>,
    background: Option<Color32>,
    font_size: Option<f32>,
    bold: Option<bool>,
    italic: Option<bool>,
    underline: Option<bool>,
}

#[derive(Default, Clone)]
struct Element {
    tag: String,
    id: String,
    classes: Vec<String>,
    inline_style: String,
    href: Option<String>,
}

struct Rule {
    selector: String,
    specificity: u16,
    style: Style,
}

pub fn parse_html(html: &str) -> Document {
    parse_html_with_stylesheets(html, &[])
}

pub fn parse_html_with_stylesheets(html: &str, stylesheets: &[String]) -> Document {
    let rules = parse_rules(html, stylesheets);
    let mut document = Document::default();
    document.title = extract_title(html);

    let mut runs = Vec::new();
    let mut stack: Vec<Element> = Vec::new();
    let mut hidden_depth = 0usize;
    let mut index = 0usize;
    let mut in_head = false;

    while index < html.len() {
        let remainder = &html[index..];
        if remainder.starts_with("<!--") {
            if let Some(end) = remainder.find("-->") {
                index += end + 3;
                continue;
            }
            break;
        }
        if remainder.starts_with('<') {
            let Some(end) = find_tag_end(remainder) else {
                break;
            };
            let raw_tag = remainder[1..end].trim();
            let (closing, name, attributes) = parse_tag(raw_tag);
            index += end + 1;
            if name.is_empty() {
                continue;
            }

            if closing {
                if name == "script" || name == "style" {
                    hidden_depth = hidden_depth.saturating_sub(1);
                }
                if name == "head" {
                    in_head = false;
                }
                if is_block_tag(&name) {
                    flush_block(&mut document, &mut runs, &stack, &rules);
                }
                pop_element(&mut stack, &name);
                continue;
            }

            if name == "head" {
                in_head = true;
            }
            if name == "script" || name == "style" {
                hidden_depth += 1;
                continue;
            }
            if hidden_depth > 0 || in_head {
                continue;
            }

            if name == "br" {
                append_run(
                    &mut runs,
                    "\n",
                    computed_style(&stack, &rules),
                    link_from_stack(&stack),
                );
                continue;
            }
            if name == "img" {
                let alt = attribute(&attributes, "alt").unwrap_or_default();
                if !alt.is_empty() {
                    append_run(
                        &mut runs,
                        &format!("[{alt}]"),
                        computed_style(&stack, &rules),
                        link_from_stack(&stack),
                    );
                }
                continue;
            }
            if name == "hr" {
                flush_block(&mut document, &mut runs, &stack, &rules);
                append_run(&mut runs, "────────────────", Style::default(), None);
                flush_block(&mut document, &mut runs, &stack, &rules);
                continue;
            }

            if is_block_tag(&name) {
                flush_block(&mut document, &mut runs, &stack, &rules);
            }
            let element = Element {
                tag: name.clone(),
                id: attribute(&attributes, "id").unwrap_or_default(),
                classes: attribute(&attributes, "class")
                    .unwrap_or_default()
                    .split_whitespace()
                    .map(str::to_owned)
                    .collect(),
                inline_style: attribute(&attributes, "style").unwrap_or_default(),
                href: attribute(&attributes, "href"),
            };
            if name == "li" {
                append_run(
                    &mut runs,
                    "• ",
                    computed_style(&stack, &rules),
                    link_from_stack(&stack),
                );
            }
            if !is_void_tag(&name) {
                stack.push(element);
            }
        } else {
            let end = remainder.find('<').unwrap_or(remainder.len());
            if hidden_depth == 0 && !in_head {
                let text = decode_entities(&remainder[..end]);
                append_run(
                    &mut runs,
                    &text,
                    computed_style(&stack, &rules),
                    link_from_stack(&stack),
                );
            }
            index += end;
        }
    }
    flush_block(&mut document, &mut runs, &stack, &rules);
    document.title = document
        .title
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    document
}

pub fn stylesheet_urls(html: &str, base_url: &str) -> Vec<String> {
    let mut urls = Vec::new();
    let mut index = 0;
    while index < html.len() {
        let remainder = &html[index..];
        if remainder.starts_with("<!--") {
            if let Some(end) = remainder.find("-->") {
                index += end + 3;
                continue;
            }
            break;
        }
        if !remainder.starts_with('<') {
            index += remainder.find('<').unwrap_or(remainder.len());
            continue;
        }
        let Some(end) = find_tag_end(remainder) else {
            break;
        };
        let (closing, name, attributes) = parse_tag(remainder[1..end].trim());
        if !closing && name == "link" {
            let rel = attribute(&attributes, "rel").unwrap_or_default();
            let is_stylesheet = rel
                .split_whitespace()
                .any(|token| token.eq_ignore_ascii_case("stylesheet"));
            if is_stylesheet {
                if let Some(href) = attribute(&attributes, "href") {
                    let url = resolve_url(base_url, &href);
                    if (url.starts_with("http://") || url.starts_with("https://"))
                        && !urls.contains(&url)
                    {
                        urls.push(url);
                    }
                }
            }
        }
        index += end + 1;
    }
    urls
}

fn flush_block(
    document: &mut Document,
    runs: &mut Vec<TextRun>,
    stack: &[Element],
    rules: &[Rule],
) {
    trim_runs(runs);
    let text = runs.iter().map(|run| run.text.as_str()).collect::<String>();
    if text.is_empty() {
        return;
    }
    let element = stack
        .iter()
        .rev()
        .find(|element| is_block_tag(&element.tag))
        .cloned()
        .unwrap_or_default();
    let mut block = Block::text(&text, &element.tag);
    let computed = computed_style(stack, rules);
    if let Some(color) = computed.color {
        block.color = color;
    }
    block.background = computed.background;
    if let Some(size) = computed.font_size {
        block.font_size = size;
    }
    block.bold = computed.bold.unwrap_or(block.bold);
    block.italic = computed.italic.unwrap_or(false);
    block.runs = std::mem::take(runs);
    block.text = block.runs.iter().map(|run| run.text.as_str()).collect();
    if block.runs.iter().all(|run| run.url.is_some()) {
        block.url = block.runs.iter().find_map(|run| run.url.clone());
    }
    if element.tag == "pre" {
        block.background = block.background.or(Some(Color32::from_rgb(245, 245, 247)));
    }
    document.blocks.push(block);
}

fn append_run(runs: &mut Vec<TextRun>, input: &str, style: Style, url: Option<String>) {
    let words = input.split_whitespace().collect::<Vec<_>>();
    if words.is_empty() {
        if let Some(last) = runs.last_mut() {
            if !last.text.ends_with(char::is_whitespace) {
                last.text.push(' ');
            }
        }
        return;
    }
    let leading_space = input.chars().next().is_some_and(char::is_whitespace);
    let trailing_space = input.chars().last().is_some_and(char::is_whitespace);
    if leading_space {
        if let Some(last) = runs.last_mut() {
            if !last.text.ends_with(char::is_whitespace) {
                last.text.push(' ');
            }
        }
    }
    let mut text = words.join(" ");
    if trailing_space {
        text.push(' ');
    }
    let run = TextRun {
        text,
        color: style.color.unwrap_or_else(|| {
            if url.is_some() {
                Color32::from_rgb(25, 95, 190)
            } else {
                Color32::from_rgb(35, 35, 38)
            }
        }),
        font_size: style.font_size.unwrap_or(16.0),
        bold: style.bold.unwrap_or(false),
        italic: style.italic.unwrap_or(false),
        underline: style.underline.unwrap_or(false),
        url,
    };
    if let Some(last) = runs.last_mut() {
        if last.color == run.color
            && last.font_size == run.font_size
            && last.bold == run.bold
            && last.italic == run.italic
            && last.underline == run.underline
            && last.url == run.url
        {
            last.text.push_str(&run.text);
            return;
        }
    }
    runs.push(run);
}

fn is_block_tag(tag: &str) -> bool {
    matches!(
        tag,
        "address"
            | "article"
            | "aside"
            | "blockquote"
            | "div"
            | "footer"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "header"
            | "li"
            | "main"
            | "ol"
            | "p"
            | "pre"
            | "section"
            | "title"
            | "ul"
    )
}

fn is_void_tag(tag: &str) -> bool {
    matches!(
        tag,
        "area" | "br" | "hr" | "img" | "input" | "meta" | "link"
    )
}

fn parse_tag(raw: &str) -> (bool, String, String) {
    let raw = raw.trim().trim_end_matches('/');
    let closing = raw.starts_with('/');
    let raw = raw.trim_start_matches('/').trim();
    let name_end = raw.find(char::is_whitespace).unwrap_or(raw.len());
    (
        closing,
        raw[..name_end].to_ascii_lowercase(),
        raw[name_end..].to_owned(),
    )
}

fn attribute(attributes: &str, name: &str) -> Option<String> {
    let bytes = attributes.as_bytes();
    let mut position = 0;
    while position < bytes.len() {
        while position < bytes.len()
            && (bytes[position].is_ascii_whitespace() || bytes[position] == b'/')
        {
            position += 1;
        }
        let start = position;
        while position < bytes.len()
            && !bytes[position].is_ascii_whitespace()
            && bytes[position] != b'='
        {
            position += 1;
        }
        if start == position {
            position += 1;
            continue;
        }
        let key = &attributes[start..position];
        while position < bytes.len() && bytes[position].is_ascii_whitespace() {
            position += 1;
        }
        if position >= bytes.len() || bytes[position] != b'=' {
            continue;
        }
        position += 1;
        while position < bytes.len() && bytes[position].is_ascii_whitespace() {
            position += 1;
        }
        if position >= bytes.len() {
            break;
        }
        let quote = bytes[position];
        let value = if quote == b'\'' || quote == b'"' {
            position += 1;
            let start = position;
            while position < bytes.len() && bytes[position] != quote {
                position += 1;
            }
            let value = attributes[start..position].to_owned();
            position = (position + 1).min(bytes.len());
            value
        } else {
            let start = position;
            while position < bytes.len() && !bytes[position].is_ascii_whitespace() {
                position += 1;
            }
            attributes[start..position].to_owned()
        };
        if key.eq_ignore_ascii_case(name) {
            return Some(decode_entities(&value));
        }
    }
    None
}

fn parse_rules(html: &str, stylesheets: &[String]) -> Vec<Rule> {
    let lower = html.to_ascii_lowercase();
    let mut rules = Vec::new();
    let mut search_from = 0;
    while let Some(start) = lower[search_from..].find("<style") {
        let start = search_from + start;
        let Some(open_end) = lower[start..].find('>') else {
            break;
        };
        let content_start = start + open_end + 1;
        let Some(close_offset) = lower[content_start..].find("</style") else {
            break;
        };
        let content_end = content_start + close_offset;
        append_css_rules(&html[content_start..content_end], &mut rules);
        search_from = content_end + "</style".len();
    }
    for stylesheet in stylesheets {
        append_css_rules(stylesheet, &mut rules);
    }
    rules
}

fn append_css_rules(css: &str, rules: &mut Vec<Rule>) {
    let css = strip_css_comments(css);
    for rule in css.split('}') {
        let Some((selector_group, declarations)) = rule.split_once('{') else {
            continue;
        };
        let style = parse_declarations(declarations);
        for selector in selector_group.split(',').map(str::trim) {
            if !selector.is_empty() {
                rules.push(Rule {
                    selector: selector.to_owned(),
                    specificity: selector_specificity(selector),
                    style: style.clone(),
                });
            }
        }
    }
}

fn strip_css_comments(css: &str) -> String {
    let mut output = String::with_capacity(css.len());
    let mut remaining = css;
    while let Some(start) = remaining.find("/*") {
        output.push_str(&remaining[..start]);
        let after_start = &remaining[start + 2..];
        let Some(end) = after_start.find("*/") else {
            return output;
        };
        remaining = &after_start[end + 2..];
    }
    output.push_str(remaining);
    output
}

fn selector_specificity(selector: &str) -> u16 {
    let ids = selector.matches('#').count() as u16;
    let classes = selector.matches('.').count() as u16;
    let tags = selector
        .split(|character: char| matches!(character, '#' | '.' | ':' | '[' | ' ' | '>' | '+' | '~'))
        .filter(|part| !part.is_empty() && *part != "*")
        .count() as u16;
    ids.saturating_mul(100)
        .saturating_add(classes.saturating_mul(10))
        .saturating_add(tags)
}

fn compute_style(element: &Element, rules: &[Rule]) -> Style {
    let mut style = Style::default();
    let mut matching: Vec<(usize, &Rule)> = rules
        .iter()
        .enumerate()
        .filter(|(_, rule)| selector_matches(element, &rule.selector))
        .collect();
    matching.sort_by_key(|(index, rule)| (rule.specificity, *index));
    for (_, rule) in matching {
        merge_style(&mut style, &rule.style);
    }
    merge_style(&mut style, &parse_declarations(&element.inline_style));
    style
}

fn selector_matches(element: &Element, selector: &str) -> bool {
    let selector = selector.trim();
    if selector.is_empty()
        || selector
            .chars()
            .any(|character| matches!(character, ':' | '[' | ']' | '>' | '+' | '~' | ' '))
    {
        return false;
    }

    let mut rest = selector;
    if rest.starts_with('*') {
        rest = &rest[1..];
    } else if rest
        .chars()
        .next()
        .is_some_and(|character| character.is_ascii_alphabetic())
    {
        let end = rest
            .find(|character: char| matches!(character, '#' | '.'))
            .unwrap_or(rest.len());
        if !rest[..end].eq_ignore_ascii_case(&element.tag) {
            return false;
        }
        rest = &rest[end..];
    }

    while !rest.is_empty() {
        let Some(kind) = rest.chars().next() else {
            return false;
        };
        if kind != '#' && kind != '.' {
            return false;
        }
        let value_start = kind.len_utf8();
        let value_end = rest[value_start..]
            .find(|character: char| matches!(character, '#' | '.'))
            .map_or(rest.len(), |offset| value_start + offset);
        if value_end == value_start {
            return false;
        }
        let value = &rest[value_start..value_end];
        let matches = if kind == '#' {
            element.id == value
        } else {
            element.classes.iter().any(|class| class == value)
        };
        if !matches {
            return false;
        }
        rest = &rest[value_end..];
    }
    true
}

fn computed_style(stack: &[Element], rules: &[Rule]) -> Style {
    let mut style = Style::default();
    for element in stack {
        match element.tag.as_str() {
            "b" | "strong" => style.bold = Some(true),
            "i" | "em" => style.italic = Some(true),
            "u" => style.underline = Some(true),
            _ => {}
        }
        merge_style(&mut style, &compute_style(element, rules));
    }
    style
}

fn link_from_stack(stack: &[Element]) -> Option<String> {
    stack
        .iter()
        .rev()
        .find(|element| element.tag == "a")
        .and_then(|element| element.href.clone())
}

fn pop_element(stack: &mut Vec<Element>, tag: &str) {
    if let Some(position) = stack.iter().rposition(|element| element.tag == tag) {
        stack.truncate(position);
    }
}

fn trim_runs(runs: &mut Vec<TextRun>) {
    if let Some(first) = runs.iter_mut().find(|run| !run.text.trim().is_empty()) {
        first.text = first.text.trim_start().to_owned();
    }
    if let Some(last) = runs
        .iter_mut()
        .rev()
        .find(|run| !run.text.trim().is_empty())
    {
        last.text = last.text.trim_end().to_owned();
    }
    runs.retain(|run| !run.text.is_empty());
}

fn find_tag_end(input: &str) -> Option<usize> {
    let mut quote = None;
    for (index, character) in input.char_indices().skip(1) {
        match (quote, character) {
            (Some(current), character) if current == character => quote = None,
            (None, '"' | '\'') => quote = Some(character),
            (None, '>') => return Some(index),
            _ => {}
        }
    }
    None
}

fn parse_declarations(input: &str) -> Style {
    let mut style = Style::default();
    for declaration in input.split(';') {
        let Some((key, value)) = declaration.split_once(':') else {
            continue;
        };
        let value = value.trim();
        match key.trim().to_ascii_lowercase().as_str() {
            "color" => style.color = parse_color(value),
            "background" | "background-color" => style.background = parse_color(value),
            "font-size" => style.font_size = parse_font_size(value),
            "font-weight" => {
                style.bold = match value {
                    "bold" | "bolder" => Some(true),
                    "normal" | "lighter" => Some(false),
                    numeric => numeric.parse::<u16>().ok().map(|weight| weight >= 600),
                }
            }
            "font-style" => {
                style.italic = match value {
                    "italic" | "oblique" => Some(true),
                    "normal" => Some(false),
                    _ => None,
                }
            }
            "text-decoration" => {
                style.underline = Some(value.split_whitespace().any(|part| part == "underline"))
            }
            _ => {}
        }
    }
    style
}

fn merge_style(target: &mut Style, source: &Style) {
    if source.color.is_some() {
        target.color = source.color;
    }
    if source.background.is_some() {
        target.background = source.background;
    }
    if source.font_size.is_some() {
        target.font_size = source.font_size;
    }
    if source.bold.is_some() {
        target.bold = source.bold;
    }
    if source.italic.is_some() {
        target.italic = source.italic;
    }
    if source.underline.is_some() {
        target.underline = source.underline;
    }
}

fn parse_color(value: &str) -> Option<Color32> {
    let value = value.trim().to_ascii_lowercase();
    let named = match value.as_str() {
        "black" => Some(Color32::BLACK),
        "white" => Some(Color32::WHITE),
        "red" => Some(Color32::RED),
        "blue" => Some(Color32::BLUE),
        "green" => Some(Color32::GREEN),
        "gray" | "grey" => Some(Color32::GRAY),
        "orange" => Some(Color32::from_rgb(255, 165, 0)),
        _ => None,
    };
    if named.is_some() {
        return named;
    }
    let hex = value.strip_prefix('#')?;
    if hex.len() == 3 {
        let mut channels = [0; 3];
        for (index, character) in hex.chars().enumerate() {
            let digit = character.to_digit(16)? as u8;
            channels[index] = digit * 17;
        }
        Some(Color32::from_rgb(channels[0], channels[1], channels[2]))
    } else if hex.len() == 6 {
        let red = u8::from_str_radix(&hex[0..2], 16).ok()?;
        let green = u8::from_str_radix(&hex[2..4], 16).ok()?;
        let blue = u8::from_str_radix(&hex[4..6], 16).ok()?;
        Some(Color32::from_rgb(red, green, blue))
    } else {
        None
    }
}

fn parse_font_size(value: &str) -> Option<f32> {
    let numeric = value
        .trim_end_matches("px")
        .trim_end_matches("pt")
        .parse::<f32>()
        .ok()?;
    (numeric > 0.0 && numeric <= 96.0).then_some(numeric)
}

fn extract_title(html: &str) -> String {
    let lower = html.to_ascii_lowercase();
    let Some(start) = lower.find("<title") else {
        return String::new();
    };
    let Some(open_end) = lower[start..].find('>') else {
        return String::new();
    };
    let content_start = start + open_end + 1;
    let Some(close_offset) = lower[content_start..].find("</title") else {
        return String::new();
    };
    let end = content_start + close_offset;
    decode_entities(&html[content_start..end])
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn decode_entities(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('&') {
        result.push_str(&rest[..start]);
        rest = &rest[start..];
        let Some(end) = rest.find(';') else {
            result.push_str(rest);
            return result;
        };
        let entity = &rest[1..end];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" | "#39" => Some('\''),
            _ => {
                if let Some(hex) = entity
                    .strip_prefix("#x")
                    .or_else(|| entity.strip_prefix("#X"))
                {
                    u32::from_str_radix(hex, 16).ok().and_then(char::from_u32)
                } else if let Some(decimal) = entity.strip_prefix('#') {
                    decimal.parse::<u32>().ok().and_then(char::from_u32)
                } else {
                    None
                }
            }
        };
        if let Some(character) = decoded {
            result.push(character);
        } else {
            result.push_str(&rest[..=end]);
        }
        rest = &rest[end + 1..];
    }
    result.push_str(rest);
    result
}

pub fn resolve_url(base: &str, target: &str) -> String {
    let target = target.trim();
    if target.starts_with("http://") || target.starts_with("https://") {
        return target.to_owned();
    }
    let Some(scheme_end) = base.find("://") else {
        return target.to_owned();
    };
    let origin_start = scheme_end + 3;
    let path_start = base[origin_start..]
        .find('/')
        .map(|offset| origin_start + offset);
    let origin = path_start.map_or(base, |offset| &base[..offset]);
    if target.starts_with("//") {
        return format!("{}:{target}", &base[..scheme_end]);
    }
    if target.starts_with('/') {
        return format!("{origin}{target}");
    }
    if target.starts_with('#') {
        return format!("{}{}", base.split('#').next().unwrap_or(base), target);
    }
    if target.starts_with('?') {
        return format!(
            "{}{}",
            base.split(['?', '#']).next().unwrap_or(base),
            target
        );
    }
    let path = path_start.map_or("/", |offset| &base[offset..]);
    let directory = path.rsplit_once('/').map_or("/", |(dir, _)| dir);
    let combined = format!("{directory}/{target}");
    let mut segments: Vec<&str> = Vec::new();
    for segment in combined.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                segments.pop();
            }
            other => segments.push(other),
        }
    }
    format!("{origin}/{}", segments.join("/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_title_blocks_links_and_entities() {
        let page = parse_html(
            "<html><head><title> A &amp; B </title></head><body><h1>Hello</h1><p>One &lt; two</p><a href='/next'>Next</a></body></html>",
        );
        assert_eq!(page.title, "A & B");
        assert!(page.blocks.iter().any(|block| block.text == "Hello"));
        assert!(page.blocks.iter().any(|block| block.text == "One < two"));
        let link = page
            .blocks
            .iter()
            .find(|block| block.text == "Next")
            .unwrap();
        assert_eq!(link.url.as_deref(), Some("/next"));
    }

    #[test]
    fn preserves_nested_inline_styles_and_links() {
        let page = parse_html(
            "<!-- ignored --><p>Read <strong>bold</strong>, <em>italic</em>, and <a href='/next?a=1&gt;0'>next</a>.</p>",
        );
        let block = page.blocks.first().unwrap();
        assert_eq!(block.text, "Read bold, italic, and next.");
        assert!(block.runs.iter().any(|run| run.text == "bold" && run.bold));
        assert!(block
            .runs
            .iter()
            .any(|run| run.text == "italic" && run.italic));
        let link = block.runs.iter().find(|run| run.url.is_some()).unwrap();
        assert_eq!(link.url.as_deref(), Some("/next?a=1>0"));
    }

    #[test]
    fn applies_basic_stylesheet_and_inline_styles() {
        let page = parse_html(
            "<style>p { color: #f00; font-size: 20px }</style><p style='background-color: #eee'>Styled</p>",
        );
        let block = page.blocks.first().unwrap();
        assert_eq!(block.color, Color32::RED);
        assert_eq!(block.font_size, 20.0);
        assert_eq!(block.background, Some(Color32::from_rgb(238, 238, 238)));
    }

    #[test]
    fn loads_external_css_rules_with_selector_specificity() {
        let html = "<p id='hero' class='card'>Styled externally</p>";
        let stylesheets =
            vec![".card { color: red } #hero { color: blue } p { font-size: 21px }".to_owned()];
        let page = parse_html_with_stylesheets(html, &stylesheets);
        let block = page.blocks.first().unwrap();
        assert_eq!(block.color, Color32::BLUE);
        assert_eq!(block.font_size, 21.0);
    }

    #[test]
    fn resolves_and_deduplicates_stylesheet_links() {
        let html = "<!-- <link rel='stylesheet' href='/ignored.css'> --><link rel='icon' href='/icon.png'><link rel='alternate stylesheet' href='../site.css?x=1&amp;y=2'><link rel='stylesheet' href='../site.css?x=1&amp;y=2'>";
        assert_eq!(
            stylesheet_urls(html, "https://example.com/docs/page.html"),
            vec!["https://example.com/site.css?x=1&y=2"]
        );
    }

    #[test]
    fn resolves_common_relative_link_forms() {
        let base = "https://example.com/docs/start.html";
        assert_eq!(
            resolve_url(base, "../next.html"),
            "https://example.com/next.html"
        );
        assert_eq!(resolve_url(base, "/about"), "https://example.com/about");
        assert_eq!(
            resolve_url(base, "https://other.test"),
            "https://other.test"
        );
    }
}
