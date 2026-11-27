use crate::span::{SourceFile, Span};

/// Error o aviso del compilador ChiquitoRL con estilo auténtico de Chiquito de la Calzada.
#[derive(Debug, Clone)]
pub struct Diagnostic {
    pub code: String,
    pub message: String,
    pub span: Span,
    pub label: Option<String>,
    pub note: Option<String>,
}

impl Diagnostic {
    pub fn error(code: impl Into<String>, message: impl Into<String>, span: Span) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            span,
            label: None,
            note: None,
        }
    }

    pub fn with_label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }

    pub fn with_note(mut self, note: impl Into<String>) -> Self {
        self.note = Some(note.into());
        self
    }

    /// Formatea el diagnóstico con archivo, línea/columna, fragmento de código y puntero `^~~~`.
    pub fn render(&self, file: &SourceFile) -> String {
        let mut out = String::new();
        out.push_str(&format!("error[{}]: {}\n", self.code, self.message));

        let line_num = self.span.line.max(1);
        let col_num = self.span.col.max(1);
        let gutter_width = line_num.to_string().len().max(2);
        let pad = " ".repeat(gutter_width);

        out.push_str(&format!(
            "{}--> {}:{}:{}\n",
            " ".repeat(gutter_width.saturating_sub(1)),
            file.name,
            line_num,
            col_num
        ));
        out.push_str(&format!("{} |\n", pad));

        let line_str = file.line_text(line_num);
        out.push_str(&format!("{:>width$} | {}\n", line_num, line_str, width = gutter_width));

        // Calcular longitud del subrayado en caracteres dentro de la misma línea.
        let caret_offset = col_num.saturating_sub(1);
        let raw_len = self.span.end.saturating_sub(self.span.start).max(1);
        let max_in_line = line_str.chars().count().saturating_sub(caret_offset).max(1);
        let underline_len = raw_len.min(max_in_line).max(1);

        let underline = if underline_len == 1 {
            "^".to_string()
        } else {
            format!("^{}", "~".repeat(underline_len - 1))
        };

        out.push_str(&format!("{} | {}{}", pad, " ".repeat(caret_offset), underline));
        if let Some(label) = &self.label {
            out.push_str(&format!(" {}", label));
        }
        out.push('\n');

        if let Some(note) = &self.note {
            out.push_str(&format!("{} |\n", pad));
            out.push_str(&format!("{} = nota: {}\n", pad, note));
        }

        out
    }
}

pub fn render_all(diagnostics: &[Diagnostic], file: &SourceFile) -> String {
    diagnostics
        .iter()
        .map(|d| d.render(file))
        .collect::<Vec<_>>()
        .join("\n")
}
