//! Frases para uma pessoa leiga: o que houve e o que fazer (I-3).

use crate::Mensagem;
use arca_motor::Erro;
use arca_motor::conferencia::Defeito;
use arca_motor::erro::{DefeitoGpt, Local, Recusa};
use arca_motor::protecao::Impedimento;
use std::io::{self, ErrorKind, IsTerminal, Write};
use std::time::{Duration, Instant};

/// Tamanho como o Explorador de Arquivos mostra: 1 GB são 1024 MB.
pub fn tamanho(bytes: u64) -> String {
    const UNIDADES: [&str; 5] = ["bytes", "KB", "MB", "GB", "TB"];
    let (mut v, mut u) = (bytes as f64, 0);
    while v >= 1024.0 && u + 1 < UNIDADES.len() {
        v /= 1024.0;
        u += 1;
    }
    let casas = usize::from(u > 0 && v < 100.0);
    format!("{v:.casas$} {}", UNIDADES[u]).replace('.', ",")
}

pub fn duracao(d: Duration) -> String {
    let s = d.as_secs();
    match (s / 3600, s / 60 % 60, s % 60) {
        (0, 0, s) => format!("{s} s"),
        (0, m, s) => format!("{m} min {s} s"),
        (h, m, _) => format!("{h} h {m} min"),
    }
}

/// Uma linha que se atualiza no lugar. Fora de um terminal, uma linha a cada 10%.
pub struct Barra {
    rotulo: &'static str,
    inicio: Instant,
    ultima: Option<Instant>,
    dezena: u64,
    terminal: bool,
}

impl Barra {
    pub fn nova(rotulo: &'static str) -> Self {
        Self {
            rotulo,
            inicio: Instant::now(),
            ultima: None,
            dezena: 0,
            terminal: io::stdout().is_terminal(),
        }
    }

    pub fn atualizar(&mut self, feito: u64, total: u64) {
        let agora = Instant::now();
        let fim = feito >= total;
        let porcento = feito * 100 / total.max(1);
        if !self.terminal {
            if porcento / 10 > self.dezena || fim {
                self.dezena = porcento / 10;
                println!("{}: {porcento}%", self.rotulo);
            }
            return;
        }
        let cedo = |u: Instant| agora - u < Duration::from_millis(500);
        if !fim && self.ultima.is_some_and(cedo) {
            return;
        }
        self.ultima = Some(agora);
        let passou = (agora - self.inicio).as_secs_f64().max(0.001);
        let por_segundo = feito as f64 / passou;
        let falta = Duration::from_secs_f64((total - feito) as f64 / por_segundo.max(1.0));
        let resto = if fim {
            format!("em {}", duracao(agora - self.inicio))
        } else {
            format!("faltam {}", duracao(falta))
        };
        print!(
            "\r{}: {porcento}%  {} de {}  {}/s  {resto}        ",
            self.rotulo,
            tamanho(feito),
            tamanho(total),
            tamanho(por_segundo as u64),
        );
        if fim {
            println!();
        }
        // A tela não atualizar não é motivo para parar a cópia.
        let _ = io::stdout().flush();
    }
}

impl From<Erro> for Mensagem {
    fn from(e: Erro) -> Self {
        Self(match e {
            Erro::Leitura { local, pos, causa } => match local {
                Local::Imagem => format!(
                    "O Windows não conseguiu ler a imagem ({causa}, posição {pos}).\n\
                     Trate esta imagem como reprovada. Confira o cabo e o disco onde ela está."
                ),
                Local::Foto { .. } => format!(
                    "A foto do volume parou de responder ({causa}, posição {pos}).\n\
                     O Windows descarta a foto quando falta espaço no disco copiado. Libere\n\
                     espaço nele, feche programas que gravam muito e tente de novo."
                ),
                Local::Disco => format!(
                    "O disco de origem não conseguiu ler um trecho ({causa}, posição {pos}).\n\
                     Pode ser defeito no disco. Copie seus arquivos importantes à mão agora,\n\
                     antes de tentar de novo."
                ),
            },
            Erro::Gravacao(causa) if causa.kind() == ErrorKind::StorageFull => {
                "O disco de destino encheu antes do fim. O arquivo incompleto foi apagado.\n\
                 Libere espaço nele ou use outro disco."
                    .into()
            }
            Erro::Gravacao(causa) => format!(
                "O Windows não conseguiu gravar no destino ({causa}).\n\
                 Confira se o disco de destino está conectado e se tem espaço."
            ),
            Erro::NaoSuportado(r) => recusa(&r),
            Erro::Gpt { copia, defeito } => {
                let oque = match defeito {
                    DefeitoGpt::CopiasDiferentes => "as duas cópias dela não são iguais",
                    DefeitoGpt::ParticoesSobrepostas => "há partições uma em cima da outra",
                    _ => "o conteúdo não passa na verificação",
                };
                format!(
                    "A tabela de partições deste disco tem defeito: {oque} ({copia:?}, {defeito:?}).\n\
                     O Arca não copia nem conserta um disco assim."
                )
            }
            Erro::FotoMenorQueParticao { particao } => format!(
                "A foto da partição {particao} é menor que a partição. O Arca não sabe copiar\n\
                 com segurança neste caso."
            ),
            Erro::SemEspaco { precisa, livre } => format!(
                "Falta espaço no destino: são precisos cerca de {}, e há {} livres.",
                tamanho(precisa),
                tamanho(livre)
            ),
            Erro::JaExiste(c) => format!(
                "Já existe {}.\nO Arca nunca substitui uma imagem. Escolha outro nome com --nome.",
                c.display()
            ),
            Erro::Vhdx(m) | Erro::Comprimida(m) => {
                format!("O arquivo não é uma imagem válida: {m}.")
            }
            Erro::Ficha(m) => format!(
                "Não foi possível ler a ficha da imagem ({m}).\n\
                 A ficha é o arquivo .ficha.txt que fica ao lado da imagem. Sem ela não há como\n\
                 conferir: trate a imagem como reprovada."
            ),
            Erro::Cancelado => "Cancelado. Nenhuma imagem foi criada.".into(),
            Erro::Ambiente(m) => m,
        })
    }
}

fn recusa(r: &Recusa) -> String {
    match r {
        Recusa::SemGpt => "Este disco não usa tabela de partições GPT. O Arca não copia disco MBR \
                           nem disco vazio."
            .into(),
        Recusa::DiscoDinamico => {
            "Este é um disco dinâmico do Windows. O Arca só copia disco básico.".into()
        }
        Recusa::StorageSpaces => {
            "Este disco faz parte dos Espaços de Armazenamento do Windows, que o Arca não copia."
                .into()
        }
        Recusa::BitLocker { particao, motivo } => bitlocker(*particao, *motivo),
        Recusa::SetorNaoSuportado { bytes } => {
            format!("Este disco usa setor de {bytes} bytes, e o formato da imagem não aceita.")
        }
    }
}

fn bitlocker(particao: u32, motivo: Impedimento) -> String {
    match motivo {
        Impedimento::Travada => format!(
            "A partição {particao} está travada pelo BitLocker. Abra essa unidade no Explorador, com a\n\
             senha ou a chave de recuperação, e repita."
        ),
        Impedimento::EmAndamento => format!(
            "O Windows ainda está criptografando ou descriptografando a partição {particao}, ou parou no\n\
             meio. Espere terminar e repita. Para acompanhar: manage-bde -status"
        ),
        Impedimento::SemEstado => format!(
            "A partição {particao} parece ter BitLocker, mas não foi possível confirmar o estado dela\n\
             com o Windows. Na dúvida, o Arca não copia. Reinicie o computador e tente de novo."
        ),
        Impedimento::SemFoto => format!(
            "A partição {particao} tem BitLocker e o Windows não tira foto dela, porque não é NTFS. Sem a\n\
             foto, a cópia sairia embaralhada e não serviria para nada."
        ),
    }
}

pub fn defeito(d: &Defeito) -> String {
    match d {
        Defeito::Tamanho {
            esperado,
            encontrado,
        } => format!("o arquivo deveria ter {esperado} bytes e tem {encontrado}"),
        Defeito::Sha256 { .. } => "o conteúdo não é o mesmo que foi copiado".into(),
        Defeito::Estrutura(e) => format!("a imagem não abre por dentro ({e})"),
        Defeito::ParticoesDiferentes => "as partições não são as da ficha".into(),
        Defeito::VolumeNtfs { particao } => {
            format!("o volume da partição {particao} não abre")
        }
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn tamanhos_como_no_explorador() {
        assert_eq!(tamanho(0), "0 bytes");
        assert_eq!(tamanho(1536), "1,5 KB");
        assert_eq!(tamanho(500_107_862_016), "466 GB");
        assert_eq!(tamanho(2_000_398_934_016), "1,8 TB");
    }

    #[test]
    fn duracoes() {
        assert_eq!(duracao(Duration::from_secs(59)), "59 s");
        assert_eq!(duracao(Duration::from_secs(61)), "1 min 1 s");
        assert_eq!(duracao(Duration::from_secs(3 * 3600 + 120)), "3 h 2 min");
    }
}
