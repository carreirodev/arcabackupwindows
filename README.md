# Arca

Programa para Windows que copia o disco inteiro do computador para um arquivo,
**sem reiniciar**, e confere se a cópia ficou fiel.

> **Fase 1 em andamento.** O Arca copia, confere, e o Windows da cópia inicia numa
> máquina virtual. Ele ainda só funciona por comandos e **ainda não restaura**.
> Não use como único backup.

## Comandos

Abra o Terminal como administrador (menu Iniciar, procure por Terminal, botão
direito, "Executar como administrador").

Ver os discos do computador, sem alterar nada:

```
arca discos
```

Copiar o disco do Windows para uma pasta num disco externo:

```
arca backup --para E:\Imagens
```

A imagem é comprimida: ocupa cerca de metade do que está em uso no disco.

Conferir de novo uma imagem antiga:

```
arca conferir "E:\Imagens\Arca 2026-12-30 14-00-00.vhdx.zst"
```

Criar o `.vhdx` comum, que o Windows e o Hyper-V abrem sem o Arca:

```
arca descompactar "E:\Imagens\Arca 2026-12-30 14-00-00.vhdx.zst"
```

Se um dia o Arca não existir mais, o programa livre `zstd` faz o mesmo:
`zstd -d arquivo.vhdx.zst`. O formato é o "seekable format" do próprio zstd.

## Disco com BitLocker

O Arca copia um disco com BitLocker, ou com a Criptografia do dispositivo, desde
que esteja destravado. **A imagem sai sem criptografia**, e o Windows restaurado
dela volta sem o BitLocker. Por isso há uma pergunta separada antes de começar.
O Arca nunca desliga nem altera o BitLocker, e não grava chave nenhuma.

## Arquivos do OneDrive

Os arquivos baixados do OneDrive vão para a imagem. Antes de copiar, o Arca diz
quanto eles ocupam. Para deixá-los só na nuvem, use o "Liberar espaço" do próprio
OneDrive depois que a sincronização terminar. O Arca não pula nem altera nada.

## Usar o computador durante a cópia

O Arca cede a vez aos outros programas no processador e no disco, e não enche a
memória com o que está gravando, para o computador continuar utilizável.
`arca descompactar` grava a imagem inteira, sem compressão, e pode demorar bem
mais que o backup.

## O que esta versão recusa

Disco MBR, BIOS antiga, disco dinâmico, Storage Spaces, partição travada pelo
BitLocker ou no meio da criptografia, e destino em rede, em FAT32 ou no mesmo
disco da origem.

## O que foi testado, e onde

| Onde | O quê |
|---|---|
| Linux, a cada envio | O motor contra ferramentas de outros autores: `mkntfs`, `ntfs-3g`, `sgdisk`, `qemu-img` e `zstd` |
| Windows Server, a cada envio | O caminho inteiro com foto, sobre discos virtuais descartáveis ([testes/prova-windows.ps1](testes/prova-windows.ps1)) |
| Windows Server, a cada envio | Disco virtual com BitLocker de verdade: a imagem sai decifrada e igual, e partição travada ou no meio da criptografia é recusada ([testes/prova-bitlocker.ps1](testes/prova-bitlocker.ps1)). |
| Windows Server inteiro numa máquina virtual, 30/12/2026 | Instalado com BitLocker e TPM. Desligado da tomada no meio de um backup, não sobrou nada com cara de imagem pronta, e o backup seguinte foi aprovado. O Windows da imagem comprimida iniciou, sem BitLocker e com o disco sem erros ([testes/prova-windows-inteiro.ps1](testes/prova-windows-inteiro.ps1)). Não roda a cada envio |
| Windows Server, 30/12/2026 | Outro programa lendo pedaços pequenos do mesmo disco durante `arca descompactar`. Em C:, antes da correção, a espera típica foi de 4 ms em duas medidas e de 533 ms em outras duas; depois, de 4 a 6 ms nas quatro. Ainda não foi medido num computador comum |
| Windows Pro, disco físico | Um backup completo do disco do Windows em uso, de 191 GB: aprovado, e aprovado de novo depois do teste abaixo (30/12/2026) |
| Hyper-V no Windows Pro | O Windows dessa imagem iniciou até a tela de entrada, sem rede ([testes/iniciar-imagem.ps1](testes/iniciar-imagem.ps1)) |
| Windows Pro, disco físico, com compressão | Um backup completo do mesmo disco: 194 GB viraram 104 GB, aprovado (30/12/2026). O Windows dessa imagem não foi iniciado: os testes de inicialização foram com a imagem sem compressão deste computador e com a comprimida da máquina virtual acima |
| Windows Home | Ainda não |
| Devolver uma imagem a um disco | Ainda não: a restauração não existe |

## Como o código está dividido

| Pasta | Papel |
|---|---|
| `crates/motor` | GPT, NTFS, VHDX, cópia, compressão e conferência. Não conhece o Windows |
| `crates/windows` | Discos, volumes e fotos do Windows. Só abre dispositivos para leitura |
| `crates/cli` | Os comandos e as frases |
