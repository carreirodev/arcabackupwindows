//! Mede uma pasta de nuvem de verdade, criada pela mesma interface do Windows
//! que o OneDrive usa. Quem mede é outro processo, porque o Windows trata de
//! outro jeito quem é dono da pasta.
#![cfg(windows)]

use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::ptr::null;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};
use windows_sys::Win32::Storage::CloudFilters::*;
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL, FILE_BASIC_INFO,
};
use windows_sys::core::HRESULT;

const MB: usize = 1 << 20;
const PASTA: &str = "ARCA_TESTE_PASTA";
/// Quantas vezes o Windows pediu algo da nuvem.
static PEDIDOS: AtomicU32 = AtomicU32::new(0);

unsafe extern "system" fn pedido(_: *const CF_CALLBACK_INFO, _: *const CF_CALLBACK_PARAMETERS) {
    PEDIDOS.fetch_add(1, Ordering::SeqCst);
}

fn larga(p: &Path) -> Vec<u16> {
    p.as_os_str().encode_wide().chain([0]).collect()
}

fn certo(passo: &str, hr: HRESULT) {
    assert!(hr >= 0, "{passo}: 0x{hr:08X}");
}

/// Cria um item que só existe na nuvem.
fn na_nuvem(pasta: &Path, nome: &str, tamanho: Option<usize>, flags: CF_PLACEHOLDER_CREATE_FLAGS) {
    let nome = larga(Path::new(nome));
    let atributos = match tamanho {
        Some(_) => FILE_ATTRIBUTE_NORMAL,
        None => FILE_ATTRIBUTE_DIRECTORY,
    };
    let mut item = CF_PLACEHOLDER_CREATE_INFO {
        RelativeFileName: nome.as_ptr(),
        FsMetadata: CF_FS_METADATA {
            BasicInfo: FILE_BASIC_INFO {
                FileAttributes: atributos,
                ..Default::default()
            },
            FileSize: tamanho.unwrap_or(0) as i64,
        },
        FileIdentity: b"arca".as_ptr().cast(),
        FileIdentityLength: 4,
        Flags: CF_PLACEHOLDER_CREATE_FLAG_MARK_IN_SYNC | flags,
        Result: 0,
        CreateUsn: 0,
    };
    let mut feitos = 0;
    // SAFETY: os ponteiros são de variáveis vivas durante a chamada.
    let hr = unsafe {
        CfCreatePlaceholders(
            larga(pasta).as_ptr(),
            &mut item,
            1,
            CF_CREATE_FLAG_STOP_ON_ERROR,
            &mut feitos,
        )
    };
    certo("CfCreatePlaceholders", hr);
    certo("item", item.Result);
}

/// O processo que mede. Sem a variável, não faz nada.
#[test]
fn medir_em_outro_processo() {
    if let Some(p) = std::env::var_os(PASTA) {
        println!("ocupado={}", arca_windows::onedrive::ocupado(p.as_ref()));
    }
}

#[test]
fn conta_so_o_que_esta_baixado_e_nao_baixa_nada() {
    let base = std::env::temp_dir().join(format!("arca-nuvem-{}", std::process::id()));
    let (raiz, fora) = (base.join("nuvem"), base.join("fora"));
    std::fs::create_dir_all(&raiz).unwrap();
    std::fs::create_dir_all(&fora).unwrap();
    std::fs::write(fora.join("grande.bin"), vec![1; 5 * MB]).unwrap();

    let (nome, versao) = (larga(Path::new("Arca teste")), larga(Path::new("1")));
    let registro = CF_SYNC_REGISTRATION {
        StructSize: size_of::<CF_SYNC_REGISTRATION>() as u32,
        ProviderName: nome.as_ptr(),
        ProviderVersion: versao.as_ptr(),
        ..Default::default()
    };
    let politicas = CF_SYNC_POLICIES {
        StructSize: size_of::<CF_SYNC_POLICIES>() as u32,
        Hydration: CF_HYDRATION_POLICY {
            Primary: CF_HYDRATION_POLICY_FULL,
            Modifier: 0,
        },
        Population: CF_POPULATION_POLICY {
            Primary: CF_POPULATION_POLICY_FULL,
            Modifier: 0,
        },
        ..Default::default()
    };
    let respostas = [
        CF_CALLBACK_TYPE_FETCH_DATA,
        CF_CALLBACK_TYPE_FETCH_PLACEHOLDERS,
        CF_CALLBACK_TYPE_NONE,
    ]
    .map(|t| CF_CALLBACK_REGISTRATION {
        Type: t,
        Callback: (t != CF_CALLBACK_TYPE_NONE).then_some(pedido as _),
    });
    let caminho = larga(&raiz);
    let mut ligacao = CF_CONNECTION_KEY::default();
    // SAFETY: as estruturas e os textos vivem até o fim do teste.
    unsafe {
        let flags = CF_REGISTER_FLAG_DISABLE_ON_DEMAND_POPULATION_ON_ROOT;
        let hr = CfRegisterSyncRoot(caminho.as_ptr(), &registro, &politicas, flags);
        certo("CfRegisterSyncRoot", hr);
        let hr = CfConnectSyncRoot(
            caminho.as_ptr(),
            respostas.as_ptr(),
            null(),
            CF_CONNECT_FLAG_NONE,
            &mut ligacao,
        );
        certo("CfConnectSyncRoot", hr);
    }

    let sem_buscar = CF_PLACEHOLDER_CREATE_FLAG_DISABLE_ON_DEMAND_POPULATION;
    na_nuvem(&raiz, "so-na-nuvem.bin", Some(50 * MB), 0);
    na_nuvem(&raiz, "incompleta", None, 0);
    na_nuvem(&raiz, "completa", None, sem_buscar);
    let completa = raiz.join("completa");
    na_nuvem(&completa, "tambem-na-nuvem.bin", Some(50 * MB), 0);
    std::fs::write(raiz.join("baixado.bin"), vec![1; MB]).unwrap();
    std::fs::write(completa.join("baixado.bin"), vec![1; 3 * MB]).unwrap();
    let atalho = Command::new("cmd")
        .args(["/c", "mklink", "/J"])
        .args([&raiz.join("atalho"), &fora])
        .stdout(Stdio::null())
        .status();
    assert!(atalho.unwrap().success());

    let saida = Command::new(std::env::current_exe().unwrap())
        .args(["medir_em_outro_processo", "--exact", "--nocapture"])
        .env(PASTA, &raiz)
        .output()
        .unwrap();
    let saida = String::from_utf8_lossy(&saida.stdout).into_owned();
    let pedidos = PEDIDOS.load(Ordering::SeqCst);

    // A contraprova: listar a pasta incompleta, sim, faz o Windows ir buscar.
    let mut listagem = Command::new("cmd")
        .args(["/c", "dir"])
        .arg(raiz.join("incompleta"))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let inicio = Instant::now();
    while PEDIDOS.load(Ordering::SeqCst) == pedidos && inicio.elapsed() < Duration::from_secs(20) {
        std::thread::sleep(Duration::from_millis(50));
    }
    let depois = PEDIDOS.load(Ordering::SeqCst);

    // SAFETY: desfaz, uma vez só, o que foi feito acima.
    unsafe {
        CfDisconnectSyncRoot(ligacao);
        CfUnregisterSyncRoot(caminho.as_ptr());
    }
    let _ = listagem.kill();
    let _ = listagem.wait();
    let _ = std::fs::remove_dir(raiz.join("atalho"));
    let _ = std::fs::remove_dir_all(&base);

    assert!(saida.contains(&format!("ocupado={}", 4 * MB)), "{saida}");
    assert_eq!(pedidos, 0, "medir foi buscar algo na nuvem");
    assert!(
        depois > pedidos,
        "o teste não percebe quando algo é buscado"
    );
}
