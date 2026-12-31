//! Quanto os arquivos baixados do OneDrive ocupam no disco (B-11).
//!
//! Nenhum arquivo é aberto: o espaço ocupado vem da listagem das pastas. Uma
//! pasta que ainda não veio toda da nuvem nem é listada, porque listar a faria
//! vir. Assim, medir não baixa nada.

use crate::sistema::*;
use crate::volume;
use std::fs::OpenOptions;
use std::io;
use std::mem::{MaybeUninit, offset_of};
use std::os::windows::ffi::OsStringExt;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use windows_sys::Win32::Foundation::ERROR_NO_MORE_FILES;
use windows_sys::Win32::Storage::FileSystem::*;

/// Soma do que está baixado em todas as pastas do OneDrive neste disco, de
/// todas as contas e de todos os usuários do computador.
pub fn baixado(disco: u32) -> u64 {
    let mut pastas = pastas();
    pastas.retain(|p| p.is_absolute() && volume::da_pasta(p).is_ok_and(|v| v.esta_no_disco(disco)));
    // Uma dentro da outra contaria em dobro.
    pastas.sort();
    pastas.dedup_by(|b, a| b.starts_with(a));
    pastas.iter().map(|p| ocupado(p)).sum()
}

/// Onde cada conta do OneDrive guarda os arquivos. O lugar é o que a Microsoft
/// documenta para quem sincroniza com a nuvem (`integrate-cloud-storage`).
fn pastas() -> Vec<PathBuf> {
    let raiz = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\SyncRootManager";
    let ler = || -> windows_registry::Result<Vec<PathBuf>> {
        let raiz = windows_registry::LOCAL_MACHINE.open(raiz)?;
        let mut pastas = vec![];
        for conta in raiz.keys()?.filter(|k| k.starts_with("OneDrive!")) {
            let Ok(chave) = raiz.open(format!(r"{conta}\UserSyncRoots")) else {
                continue;
            };
            let valores = chave.values()?;
            pastas.extend(valores.filter_map(|(_, v)| Some(String::try_from(v).ok()?.into())));
        }
        Ok(pastas)
    };
    // Sem a chave, não há OneDrive.
    ler().unwrap_or_default()
}

/// Espaço ocupado de verdade pelos arquivos de uma pasta e das de dentro dela.
/// Pasta que não abre fica de fora: isto é informação, e não parte da cópia.
pub fn ocupado(pasta: &Path) -> u64 {
    let mut total = 0;
    let mut faltam = vec![PathBuf::from(format!(r"\\?\{}", pasta.display()))];
    while let Some(p) = faltam.pop() {
        let _ = listar(&p, &mut |nome, item| {
            if item.FileAttributes & FILE_ATTRIBUTE_DIRECTORY == 0 {
                total += item.AllocationSize as u64;
            } else if nome != "." && nome != ".." && da_para_listar(item) {
                faltam.push(p.join(nome));
            }
        });
    }
    total
}

fn da_para_listar(pasta: &FILE_FULL_DIR_INFO) -> bool {
    /// Bit dos atalhos que levam a outro lugar (`IsReparseTagNameSurrogate`).
    const LEVA_A_OUTRO_LUGAR: u32 = 0x2000_0000;
    let a = pasta.FileAttributes;
    let na_nuvem = FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS | FILE_ATTRIBUTE_RECALL_ON_OPEN;
    // Num ponto de nova análise, `EaSize` traz o tipo dele ([MS-FSCC] 2.4).
    let atalho = a & FILE_ATTRIBUTE_REPARSE_POINT != 0 && pasta.EaSize & LEVA_A_OUTRO_LUGAR != 0;
    a & na_nuvem == 0 && !atalho
}

fn listar(
    pasta: &Path,
    cada: &mut dyn FnMut(std::ffi::OsString, &FILE_FULL_DIR_INFO),
) -> io::Result<()> {
    const NOME: usize = offset_of!(FILE_FULL_DIR_INFO, FileName);
    let f = OpenOptions::new()
        .access_mode(FILE_LIST_DIRECTORY)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .custom_flags(
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_OPEN_NO_RECALL,
        )
        .open(pasta)?;
    let mut buf = vec![MaybeUninit::new(0u64); 8192];
    loop {
        // SAFETY: o buffer está vivo, é alinhado a 8 e o tamanho é o dele.
        let ok = unsafe {
            GetFileInformationByHandleEx(
                f.as_raw_handle(),
                FileFullDirectoryInfo,
                buf.as_mut_ptr().cast(),
                size_of_val(&buf[..]) as u32,
            )
        };
        match verificar(ok) {
            Ok(()) => {}
            Err(e) if e.raw_os_error() == Some(ERROR_NO_MORE_FILES as i32) => return Ok(()),
            Err(e) => return Err(e),
        }
        let mut pos = 0;
        loop {
            // SAFETY: o Windows encadeia os itens dentro do buffer, alinhados a
            // 8, e o nome vem logo depois da parte fixa de cada um.
            let (item, nome) = unsafe {
                let p = buf.as_ptr().cast::<u8>().add(pos);
                let item = p.cast::<FILE_FULL_DIR_INFO>().read();
                let n = item.FileNameLength as usize / 2;
                (item, std::slice::from_raw_parts(p.add(NOME).cast(), n))
            };
            cada(std::ffi::OsString::from_wide(nome), &item);
            if item.NextEntryOffset == 0 {
                break;
            }
            pos += item.NextEntryOffset as usize;
        }
    }
}
