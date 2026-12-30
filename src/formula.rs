//! 把简单的 LaTeX 公式写成普通符号。豆瓣不能显示公式。

/// 有一处转不了就返回 `None`，免得只转一半，意思反而变了。
pub fn to_text(tex: &str) -> Option<String> {
    let mut reader = Reader {
        rest: tex.trim(),
        out: String::new(),
    };
    reader.read(false)?;
    let words: Vec<&str> = reader.out.split_whitespace().collect();
    let text = words.join(" ");
    (!text.is_empty()).then_some(text)
}

/// 每个字都有上标或下标写法时才返回。
pub fn script(text: &str, is_super: bool) -> Option<String> {
    let (from, to) = if is_super {
        (
            "0123456789+-=()abcdefghijklmnoprstuvwxyz′°*",
            "⁰¹²³⁴⁵⁶⁷⁸⁹⁺⁻⁼⁽⁾ᵃᵇᶜᵈᵉᶠᵍʰⁱʲᵏˡᵐⁿᵒᵖʳˢᵗᵘᵛʷˣʸᶻ′°*",
        )
    } else {
        (
            "0123456789+-=()aehijklmnoprstuvxβγρφχ",
            "₀₁₂₃₄₅₆₇₈₉₊₋₌₍₎ₐₑₕᵢⱼₖₗₘₙₒₚᵣₛₜᵤᵥₓᵦᵧᵨᵩᵪ",
        )
    };
    let text = text.chars().filter(|c| !c.is_whitespace());
    text.map(|c| to.chars().nth(from.chars().position(|f| f == c)?))
        .collect()
}

struct Reader<'a> {
    rest: &'a str,
    out: String,
}

impl Reader<'_> {
    /// 读到结尾，或读到与开头配对的 `}`。
    fn read(&mut self, in_group: bool) -> Option<()> {
        while let Some(c) = self.next() {
            match c {
                '}' => return in_group.then_some(()),
                '{' => self.read(true)?,
                '^' | '_' => {
                    let text = self.argument()?;
                    self.out.push_str(&script(&text, c == '^')?);
                }
                '\\' => self.command()?,
                '\'' => self.out.push('′'),
                '~' => self.out.push(' '),
                '&' | '$' | '#' | '%' => return None,
                c => self.out.push(c),
            }
        }
        (!in_group).then_some(())
    }

    fn next(&mut self) -> Option<char> {
        let c = self.rest.chars().next()?;
        self.rest = &self.rest[c.len_utf8()..];
        Some(c)
    }

    /// 命令或上下标后面的一个字符、一个命令，或花括号里的内容。
    fn argument(&mut self) -> Option<String> {
        self.rest = self.rest.trim_start();
        let start = self.out.len();
        match self.next()? {
            '{' => self.read(true)?,
            '\\' => self.command()?,
            c if c.is_alphanumeric() || "+-*'".contains(c) => {
                self.out.push(if c == '\'' { '′' } else { c });
            }
            _ => return None,
        }
        Some(self.out.split_off(start))
    }

    fn command(&mut self) -> Option<()> {
        let length = self.rest.find(|c: char| !c.is_ascii_alphabetic());
        let (name, rest) = self.rest.split_at(length.unwrap_or(self.rest.len()));
        if name.is_empty() {
            match self.next()? {
                c @ ('{' | '}' | '%' | '$' | '#' | '&' | '_') => self.out.push(c),
                '|' => self.out.push('‖'),
                ',' | ';' | ':' | ' ' => self.out.push(' '),
                '!' => {}
                _ => return None,
            }
            return Some(());
        }
        self.rest = rest;
        match name {
            "text" | "mathrm" | "mathbf" | "mathit" | "operatorname" | "textbf" | "textit"
            | "boldsymbol" => {
                let text = self.argument()?;
                self.out.push_str(&text);
            }
            "mathbb" => {
                let letter = match self.argument()?.as_str() {
                    "R" => 'ℝ',
                    "N" => 'ℕ',
                    "Z" => 'ℤ',
                    "Q" => 'ℚ',
                    "C" => 'ℂ',
                    "P" => 'ℙ',
                    _ => return None,
                };
                self.out.push(letter);
            }
            "sqrt" => {
                let inside = self.argument()?;
                if inside.trim().chars().all(char::is_alphanumeric) {
                    self.out += &format!("√{}", inside.trim());
                } else {
                    self.out += &format!("√({})", inside.trim());
                }
            }
            // 只是让括号变大。
            "left" | "right" | "big" | "Big" => {
                self.rest = self.rest.strip_prefix('.').unwrap_or(self.rest);
            }
            "quad" | "qquad" => self.out.push(' '),
            "sin" | "cos" | "tan" | "log" | "ln" | "exp" | "max" | "min" | "det" | "dim"
            | "ker" | "mod" => self.out.push_str(name),
            _ => {
                let symbol = SYMBOLS.iter().find(|(known, _)| *known == name)?;
                self.out.push_str(symbol.1);
            }
        }
        Some(())
    }
}

const SYMBOLS: [(&str, &str); 104] = [
    ("alpha", "α"),
    ("beta", "β"),
    ("gamma", "γ"),
    ("delta", "δ"),
    ("epsilon", "ϵ"),
    ("varepsilon", "ε"),
    ("zeta", "ζ"),
    ("eta", "η"),
    ("theta", "θ"),
    ("iota", "ι"),
    ("kappa", "κ"),
    ("lambda", "λ"),
    ("mu", "μ"),
    ("nu", "ν"),
    ("xi", "ξ"),
    ("pi", "π"),
    ("rho", "ρ"),
    ("sigma", "σ"),
    ("tau", "τ"),
    ("upsilon", "υ"),
    ("phi", "φ"),
    ("varphi", "φ"),
    ("chi", "χ"),
    ("psi", "ψ"),
    ("omega", "ω"),
    ("Gamma", "Γ"),
    ("Delta", "Δ"),
    ("Theta", "Θ"),
    ("Lambda", "Λ"),
    ("Xi", "Ξ"),
    ("Pi", "Π"),
    ("Sigma", "Σ"),
    ("Phi", "Φ"),
    ("Psi", "Ψ"),
    ("Omega", "Ω"),
    ("le", "≤"),
    ("leq", "≤"),
    ("ge", "≥"),
    ("geq", "≥"),
    ("ne", "≠"),
    ("neq", "≠"),
    ("ll", "≪"),
    ("gg", "≫"),
    ("approx", "≈"),
    ("equiv", "≡"),
    ("sim", "∼"),
    ("simeq", "≃"),
    ("cong", "≅"),
    ("propto", "∝"),
    ("pm", "±"),
    ("mp", "∓"),
    ("times", "×"),
    ("div", "÷"),
    ("cdot", "·"),
    ("ast", "*"),
    ("circ", "°"),
    ("bullet", "•"),
    ("oplus", "⊕"),
    ("otimes", "⊗"),
    ("in", "∈"),
    ("notin", "∉"),
    ("ni", "∋"),
    ("subset", "⊂"),
    ("subseteq", "⊆"),
    ("supset", "⊃"),
    ("supseteq", "⊇"),
    ("cup", "∪"),
    ("cap", "∩"),
    ("setminus", "∖"),
    ("emptyset", "∅"),
    ("varnothing", "∅"),
    ("forall", "∀"),
    ("exists", "∃"),
    ("nexists", "∄"),
    ("neg", "¬"),
    ("lnot", "¬"),
    ("land", "∧"),
    ("wedge", "∧"),
    ("lor", "∨"),
    ("vee", "∨"),
    ("vdash", "⊢"),
    ("models", "⊨"),
    ("Box", "□"),
    ("Diamond", "◇"),
    ("to", "→"),
    ("rightarrow", "→"),
    ("leftarrow", "←"),
    ("leftrightarrow", "↔"),
    ("Rightarrow", "⇒"),
    ("Leftarrow", "⇐"),
    ("Leftrightarrow", "⇔"),
    ("implies", "⇒"),
    ("iff", "⇔"),
    ("mapsto", "↦"),
    ("infty", "∞"),
    ("partial", "∂"),
    ("nabla", "∇"),
    ("ldots", "…"),
    ("dots", "…"),
    ("cdots", "⋯"),
    ("therefore", "∴"),
    ("because", "∵"),
    ("prime", "′"),
    ("mid", "|"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simple_formulas_become_plain_symbols() {
        for (tex, text) in [
            (r"x^2 + \alpha \le 5", "x² + α ≤ 5"),
            (r"E=mc^2", "E=mc²"),
            (r"a_{n+1} = \sqrt{2} a_n", "aₙ₊₁ = √2 aₙ"),
            (r"\sqrt{a+b}", "√(a+b)"),
            (r"\forall x \in \mathbb{R}", "∀ x ∈ ℝ"),
            (r"90^\circ, f'(x)", "90°, f′(x)"),
            (r"\left( p \to q \right) \land \neg r", "( p → q ) ∧ ¬ r"),
            (r"\{x \mid x\}", "{x | x}"),
        ] {
            assert_eq!(to_text(tex).unwrap_or_default(), text, "{tex}");
        }
    }

    #[test]
    fn a_formula_is_never_half_converted() {
        for tex in [
            r"\frac{1}{2}",
            r"x^{\frac{1}{2}}",
            r"\int_0^1 x",
            r"\begin{matrix} a & b \end{matrix}",
            "x^Q",
            "{x",
            "x}",
            "",
        ] {
            assert_eq!(to_text(tex), None, "{tex}");
        }
    }
}
