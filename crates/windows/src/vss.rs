//! Fotos dos volumes pelo VSS (B-2 e B-8).
//!
//! A foto é do tipo `VSS_CTX_BACKUP`: não é persistente. O Windows a apaga
//! quando o Arca a solta, quando o processo morre e quando o computador
//! reinicia. Por isso não existe foto esquecida para procurar depois, nem risco
//! de apagar a de outro programa.
//!
//! O comando `vssadmin create shadow` faria parecido, mas só existe no Windows
//! Server. A interface usada aqui existe em todas as edições, inclusive a Home.

use crate::sistema::*;
use crate::volume::Volume;
use arca_motor::fonte::Fonte;
use std::ffi::c_void;
use std::fs::File;
use std::io;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{RPC_E_TOO_LATE, SysFreeString};
use windows_sys::Win32::System::Com::*;
use windows_sys::Win32::System::Ioctl::{
    FSCTL_ALLOW_EXTENDED_DASD_IO, GET_LENGTH_INFORMATION, IOCTL_DISK_GET_LENGTH_INFO,
};
use windows_sys::core::{BSTR, GUID, HRESULT};

const VSS_CTX_BACKUP: i32 = 0;
const VSS_BT_COPY: i32 = 5;
const VSS_S_ASYNC_FINISHED: HRESULT = 0x0004_230A;
const VSS_WS_FAILED_AT_IDENTIFY: i32 = 6;
const INFINITO: u32 = u32::MAX;
const NULO: GUID = GUID::from_u128(0);

/// Estes dois participantes apagam arquivos de dentro da foto (índice de busca,
/// caches e outros "temporários"), para economizar espaço. O Arca promete o
/// disco como ele está, então eles ficam de fora.
const APAGAM_ARQUIVOS: [GUID; 2] = [
    // Shadow Copy Optimization Writer
    GUID::from_u128(0x4DC3BDD4_AB48_4D07_ADB0_3BEE2926FD7F),
    // MSSearch Service Writer
    GUID::from_u128(0xCD3F2362_8BEF_46C7_9181_D62844CDC0B2),
];

#[link(name = "vssapi.dll", kind = "raw-dylib", modifiers = "+verbatim")]
unsafe extern "system" {
    fn CreateVssBackupComponentsInternal(saida: *mut *mut Componentes) -> HRESULT;
    fn VssFreeSnapshotPropertiesInternal(p: *mut Propriedades);
}

type Ponteiro = *const c_void;
type Assinc = unsafe extern "system" fn(*mut Componentes, *mut *mut Assincrono) -> HRESULT;

#[repr(C)]
struct Componentes {
    vtbl: *const VtblComponentes,
}

/// `IVssBackupComponents`, na ordem de `vsbackup.h`. Só os métodos usados têm
/// assinatura; os outros guardam o lugar.
#[repr(C)]
struct VtblComponentes {
    _query_interface: Ponteiro,
    _add_ref: Ponteiro,
    release: unsafe extern "system" fn(*mut Componentes) -> u32,
    _get_writer_components_count: Ponteiro,
    _get_writer_components: Ponteiro,
    initialize_for_backup: unsafe extern "system" fn(*mut Componentes, BSTR) -> HRESULT,
    set_backup_state: unsafe extern "system" fn(*mut Componentes, u8, u8, i32, u8) -> HRESULT,
    _initialize_for_restore: Ponteiro,
    _set_restore_state: Ponteiro,
    gather_writer_metadata: Assinc,
    _get_writer_metadata_count: Ponteiro,
    _get_writer_metadata: Ponteiro,
    free_writer_metadata: unsafe extern "system" fn(*mut Componentes) -> HRESULT,
    _add_component: Ponteiro,
    prepare_for_backup: Assinc,
    abort_backup: unsafe extern "system" fn(*mut Componentes) -> HRESULT,
    gather_writer_status: Assinc,
    get_writer_status_count: unsafe extern "system" fn(*mut Componentes, *mut u32) -> HRESULT,
    free_writer_status: unsafe extern "system" fn(*mut Componentes) -> HRESULT,
    get_writer_status: unsafe extern "system" fn(
        *mut Componentes,
        u32,
        *mut GUID,
        *mut GUID,
        *mut BSTR,
        *mut i32,
        *mut HRESULT,
    ) -> HRESULT,
    _set_backup_succeeded: Ponteiro,
    _set_backup_options: Ponteiro,
    _set_selected_for_restore: Ponteiro,
    _set_restore_options: Ponteiro,
    _set_additional_restores: Ponteiro,
    _set_previous_backup_stamp: Ponteiro,
    _save_as_xml: Ponteiro,
    backup_complete: Assinc,
    _add_alternative_location_mapping: Ponteiro,
    _add_restore_subcomponent: Ponteiro,
    _set_file_restore_status: Ponteiro,
    _add_new_target: Ponteiro,
    _set_ranges_file_path: Ponteiro,
    _pre_restore: Ponteiro,
    _post_restore: Ponteiro,
    set_context: unsafe extern "system" fn(*mut Componentes, i32) -> HRESULT,
    start_snapshot_set: unsafe extern "system" fn(*mut Componentes, *mut GUID) -> HRESULT,
    add_to_snapshot_set:
        unsafe extern "system" fn(*mut Componentes, *const u16, GUID, *mut GUID) -> HRESULT,
    do_snapshot_set: Assinc,
    _delete_snapshots: Ponteiro,
    _import_snapshots: Ponteiro,
    _break_snapshot_set: Ponteiro,
    get_snapshot_properties:
        unsafe extern "system" fn(*mut Componentes, GUID, *mut Propriedades) -> HRESULT,
    _query: Ponteiro,
    _is_volume_supported: Ponteiro,
    disable_writer_classes:
        unsafe extern "system" fn(*mut Componentes, *const GUID, u32) -> HRESULT,
}

#[repr(C)]
struct Assincrono {
    vtbl: *const VtblAssincrono,
}

/// `IVssAsync`, de `vss.h`.
#[repr(C)]
struct VtblAssincrono {
    _query_interface: Ponteiro,
    _add_ref: Ponteiro,
    release: unsafe extern "system" fn(*mut Assincrono) -> u32,
    _cancel: Ponteiro,
    wait: unsafe extern "system" fn(*mut Assincrono, u32) -> HRESULT,
    query_status: unsafe extern "system" fn(*mut Assincrono, *mut HRESULT, *mut i32) -> HRESULT,
}

/// `VSS_SNAPSHOT_PROP`, de `vss.h`.
#[repr(C)]
struct Propriedades {
    _id: GUID,
    _conjunto: GUID,
    _quantas: i32,
    dispositivo: *mut u16,
    _volume: *mut u16,
    _maquina_de_origem: *mut u16,
    _maquina_do_servico: *mut u16,
    _nome_exposto: *mut u16,
    _caminho_exposto: *mut u16,
    _provedor: GUID,
    _atributos: i32,
    _criada_em: i64,
    _estado: i32,
}

/// Um programa que não conseguiu se preparar para a foto. Os arquivos dele
/// entram na imagem como se tivesse faltado luz.
#[derive(Debug, Clone)]
pub struct ParticipanteComFalha {
    pub nome: String,
    pub codigo: u32,
}

struct Uma {
    id: GUID,
    inicio_particao: u64,
    dispositivo: String,
}

/// Fotos de um conjunto de volumes, todas do mesmo instante.
///
/// Soltar este valor apaga as fotos.
pub struct Fotos {
    vss: *mut Componentes,
    fotos: Vec<Uma>,
    pub com_falha: Vec<ParticipanteComFalha>,
    encerrado: bool,
}

fn verificar_hr(passo: &'static str, hr: HRESULT) -> R<()> {
    if hr < 0 {
        Err(Falha::Vss {
            passo,
            codigo: hr as u32,
        })
    } else {
        Ok(())
    }
}

/// Prepara o COM para este processo, como a documentação do VSS pede.
fn iniciar_com() -> R<()> {
    // SAFETY: parâmetros nulos são os documentados.
    unsafe {
        verificar_hr(
            "CoInitializeEx",
            CoInitializeEx(null(), COINIT_MULTITHREADED as u32),
        )?;
        let hr = CoInitializeSecurity(
            null_mut(),
            -1,
            null(),
            null(),
            RPC_C_AUTHN_LEVEL_PKT_PRIVACY,
            RPC_C_IMP_LEVEL_IDENTIFY,
            null(),
            EOAC_NONE as u32,
            null(),
        );
        // Só pode ser feito uma vez por processo; na segunda já está pronto.
        if hr == RPC_E_TOO_LATE {
            return Ok(());
        }
        verificar_hr("CoInitializeSecurity", hr)
    }
}

impl Fotos {
    /// Tira a foto de todos os volumes de uma vez.
    ///
    /// Cada volume precisa estar inteiro num pedaço só de disco.
    pub fn tirar(volumes: &[&Volume]) -> R<Self> {
        iniciar_com()?;
        let mut vss = null_mut();
        // SAFETY: a função devolve um objeto COM, solto em `Drop`.
        verificar_hr("CreateVssBackupComponents", unsafe {
            CreateVssBackupComponentsInternal(&mut vss)
        })?;
        // Daqui em diante, qualquer saída antecipada solta o objeto.
        let mut s = Self {
            vss,
            fotos: vec![],
            com_falha: vec![],
            encerrado: false,
        };
        // SAFETY: `vss` é válido e a tabela segue vsbackup.h.
        let t = unsafe { &*(*vss).vtbl };
        // SAFETY: idem; os textos passados terminam em zero e vivem durante a chamada.
        unsafe {
            verificar_hr(
                "InitializeForBackup",
                (t.initialize_for_backup)(vss, null()),
            )?;
            verificar_hr("SetContext", (t.set_context)(vss, VSS_CTX_BACKUP))?;
            // Sem escolher componentes, com estado do sistema, do tipo cópia: o
            // tipo cópia não mexe no histórico de backup de outros programas.
            verificar_hr(
                "SetBackupState",
                (t.set_backup_state)(vss, 0, 1, VSS_BT_COPY, 0),
            )?;
            verificar_hr(
                "DisableWriterClasses",
                (t.disable_writer_classes)(
                    vss,
                    APAGAM_ARQUIVOS.as_ptr(),
                    APAGAM_ARQUIVOS.len() as u32,
                ),
            )?;
            s.esperar("GatherWriterMetadata", t.gather_writer_metadata)?;
            verificar_hr("FreeWriterMetadata", (t.free_writer_metadata)(vss))?;

            let mut conjunto = NULO;
            verificar_hr(
                "StartSnapshotSet",
                (t.start_snapshot_set)(vss, &mut conjunto),
            )?;
            for v in volumes {
                let mut id = NULO;
                verificar_hr(
                    "AddToSnapshotSet",
                    (t.add_to_snapshot_set)(vss, larga(&v.nome).as_ptr(), NULO, &mut id),
                )?;
                s.fotos.push(Uma {
                    id,
                    inicio_particao: v.pedacos[0].inicio,
                    dispositivo: String::new(),
                });
            }
            s.esperar("PrepareForBackup", t.prepare_for_backup)?;
            s.esperar("DoSnapshotSet", t.do_snapshot_set)?;
        }
        for i in 0..s.fotos.len() {
            s.fotos[i].dispositivo = s.dispositivo(&s.fotos[i].id)?;
        }
        s.com_falha = s.participantes_com_falha()?;
        Ok(s)
    }

    /// Chama um método que trabalha em segundo plano e espera terminar.
    fn esperar(&self, passo: &'static str, metodo: Assinc) -> R<()> {
        let mut a = null_mut();
        // SAFETY: o método devolve um IVssAsync válido, solto no fim.
        unsafe {
            verificar_hr(passo, metodo(self.vss, &mut a))?;
            let t = &*(*a).vtbl;
            let mut resultado = 0;
            let mut hr = (t.wait)(a, INFINITO);
            if hr >= 0 {
                hr = (t.query_status)(a, &mut resultado, null_mut());
            }
            (t.release)(a);
            verificar_hr(passo, hr)?;
            verificar_hr(passo, resultado)?;
            if resultado != VSS_S_ASYNC_FINISHED {
                return Err(Falha::Vss {
                    passo,
                    codigo: resultado as u32,
                });
            }
        }
        Ok(())
    }

    fn dispositivo(&self, id: &GUID) -> R<String> {
        // SAFETY: a estrutura é preenchida pelo VSS e liberada por ele; o texto
        // termina em zero.
        unsafe {
            let mut p: Propriedades = std::mem::zeroed();
            let t = &*(*self.vss).vtbl;
            verificar_hr(
                "GetSnapshotProperties",
                (t.get_snapshot_properties)(self.vss, *id, &mut p),
            )?;
            let nome = if p.dispositivo.is_null() {
                String::new()
            } else {
                let n = (0..).take_while(|i| *p.dispositivo.add(*i) != 0).count();
                String::from_utf16_lossy(std::slice::from_raw_parts(p.dispositivo, n))
            };
            VssFreeSnapshotPropertiesInternal(&mut p);
            Ok(nome)
        }
    }

    fn participantes_com_falha(&self) -> R<Vec<ParticipanteComFalha>> {
        // SAFETY: `vss` é válido; os textos devolvidos são BSTR e são liberados.
        unsafe {
            let t = &*(*self.vss).vtbl;
            self.esperar("GatherWriterStatus", t.gather_writer_status)?;
            let mut n = 0;
            verificar_hr(
                "GetWriterStatusCount",
                (t.get_writer_status_count)(self.vss, &mut n),
            )?;
            let mut lista = vec![];
            for i in 0..n {
                let (mut instancia, mut classe) = (NULO, NULO);
                let mut nome: BSTR = null();
                let (mut estado, mut falha) = (0, 0);
                verificar_hr(
                    "GetWriterStatus",
                    (t.get_writer_status)(
                        self.vss,
                        i,
                        &mut instancia,
                        &mut classe,
                        &mut nome,
                        &mut estado,
                        &mut falha,
                    ),
                )?;
                let texto = if nome.is_null() {
                    String::new()
                } else {
                    let n = (0..).take_while(|i| *nome.add(*i) != 0).count();
                    String::from_utf16_lossy(std::slice::from_raw_parts(nome, n))
                };
                SysFreeString(nome);
                if estado >= VSS_WS_FAILED_AT_IDENTIFY || falha < 0 {
                    lista.push(ParticipanteComFalha {
                        nome: texto,
                        codigo: falha as u32,
                    });
                }
            }
            verificar_hr("FreeWriterStatus", (t.free_writer_status)(self.vss))?;
            Ok(lista)
        }
    }

    /// Abre as fotos para leitura.
    pub fn abrir(&self) -> R<Vec<arca_motor::plano::Foto>> {
        self.fotos
            .iter()
            .map(|f| {
                Ok(arca_motor::plano::Foto {
                    inicio_particao: f.inicio_particao,
                    fonte: Box::new(
                        FotoAberta::abrir(&f.dispositivo)
                            .map_err(|e| Falha::de("abrir a foto", e))?,
                    ),
                })
            })
            .collect()
    }

    /// Encerra o backup do lado do VSS e apaga as fotos.
    ///
    /// Falha se alguma delas já não existir: o Windows descarta fotos quando
    /// falta espaço, e uma cópia feita através disso não vale.
    pub fn encerrar(mut self) -> R<()> {
        for f in &self.fotos {
            self.dispositivo(&f.id)?;
        }
        // SAFETY: `vss` é válido até o `Drop`, no fim deste método.
        let t = unsafe { &*(*self.vss).vtbl };
        self.esperar("BackupComplete", t.backup_complete)?;
        self.encerrado = true;
        Ok(())
    }
}

impl Drop for Fotos {
    fn drop(&mut self) {
        // SAFETY: última referência ao objeto. Soltar um contexto VSS_CTX_BACKUP
        // apaga as fotos dele.
        unsafe {
            let t = &*(*self.vss).vtbl;
            if !self.encerrado {
                (t.abort_backup)(self.vss);
            }
            (t.release)(self.vss);
        }
    }
}

struct FotoAberta {
    arquivo: File,
    tamanho: u64,
}

impl FotoAberta {
    fn abrir(dispositivo: &str) -> io::Result<Self> {
        let arquivo = abrir_para_ler(dispositivo)?;
        // SAFETY: a estrutura só tem um inteiro.
        let l: GET_LENGTH_INFORMATION =
            unsafe { ioctl_de(&arquivo, IOCTL_DISK_GET_LENGTH_INFO, &[])? };
        // Sem isto o NTFS não deixa ler a cópia de reserva do setor de boot, que
        // fica depois do último cluster. Não é permissão de escrita.
        ioctl(&arquivo, FSCTL_ALLOW_EXTENDED_DASD_IO, &[], &mut [])?;
        Ok(Self {
            arquivo,
            tamanho: l.Length as u64,
        })
    }
}

impl Fonte for FotoAberta {
    fn tamanho(&self) -> u64 {
        self.tamanho
    }

    fn ler_em(&mut self, pos: u64, buf: &mut [u8]) -> io::Result<()> {
        ler_tudo_em(&self.arquivo, pos, buf)
    }
}
