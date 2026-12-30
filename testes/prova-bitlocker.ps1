# Prova com BitLocker de verdade (K-1 a K-7, R-4 e R-5).
#
# So mexe em discos virtuais que ele mesmo cria, dentro da pasta de trabalho.
# Foi feito para a maquina descartavel do GitHub. Para rodar em outro lugar:
# terminal de administrador, uns 10 GB livres, e as letras S:, T: e U: sem uso.
# As chaves de recuperacao sao dos discos de teste, e mesmo assim nao aparecem.
#
#   testes\prova-bitlocker.ps1 -Arca arca.exe -Trabalho C:\prova

param(
    [Parameter(Mandatory)] [string] $Arca,
    [Parameter(Mandatory)] [string] $Trabalho
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$Arca = (Resolve-Path $Arca).Path
if (Test-Path $Trabalho) { throw "$Trabalho ja existe" }
foreach ($l in 'S', 'T', 'U') { if (Test-Path "${l}:\") { throw "a letra ${l}: esta em uso" } }
New-Item -ItemType Directory $Trabalho | Out-Null
$imagens = Join-Path $Trabalho 'imagens'
New-Item -ItemType Directory $imagens | Out-Null

. $PSScriptRoot\comum.ps1

function Disco($nome, $mb) {
    $arquivo = Join-Path $Trabalho $nome
    "create vdisk file=`"$arquivo`" maximum=$mb type=expandable" | diskpart | Out-Null
    $n = Montar $arquivo ReadWrite
    Initialize-Disk $n -PartitionStyle GPT
    return $n
}
# ConversionStatus/ProtectionStatus. 1/1 e cifrado e ligado; 0/0 e sem BitLocker.
function Estado($letra) {
    $v = Get-CimInstance -Namespace root/CIMV2/Security/MicrosoftVolumeEncryption Win32_EncryptableVolume |
        Where-Object DriveLetter -eq "${letra}:"
    return "$($v.ConversionStatus)/$($v.ProtectionStatus)"
}
function Esperar-Estado($letra, $estado) {
    $fim = (Get-Date).AddMinutes(4)
    while ((Estado $letra) -ne $estado -and (Get-Date) -lt $fim) { Start-Sleep -Milliseconds 500 }
    Exigir ((Estado $letra) -eq $estado) "${letra}: no estado $estado"
}
function Proteger($letra, [switch] $tudo) {
    # Os avisos trazem a chave de recuperacao.
    Enable-BitLocker "${letra}:" -RecoveryPasswordProtector -UsedSpaceOnly:(-not $tudo) `
        -SkipHardwareTest -WarningAction SilentlyContinue 3>$null | Out-Null
}
# O que o setor de boot diz, lido do disco e nao do volume.
function Assinatura($letra) {
    $p = Get-Partition -DriveLetter $letra
    $f = [IO.File]::Open("\\.\PhysicalDrive$($p.DiskNumber)", 'Open', 'Read', 'ReadWrite')
    try {
        $null = $f.Seek($p.Offset, 'Begin')
        $b = [byte[]]::new(512)
        $null = $f.Read($b, 0, 512)
    } finally { $f.Close() }
    return [Text.Encoding]::ASCII.GetString($b, 3, 8)
}

Passo 'Disco de origem'
$n = Disco 'origem.vhdx' 3072
Get-Partition -DiskNumber $n -ErrorAction SilentlyContinue | Remove-Partition -Confirm:$false
New-Partition -DiskNumber $n -Size 100MB -GptType '{c12a7328-f81f-11d2-ba4b-00a0c93ec93b}' |
    Format-Volume -FileSystem FAT32 -Force | Out-Null
New-Partition -DiskNumber $n -Size 16MB -GptType '{e3c9e316-0b5c-4db8-817d-f92df00215ae}' | Out-Null
New-Partition -DiskNumber $n -Size 2GB -DriveLetter S |
    Format-Volume -FileSystem NTFS -NewFileSystemLabel Origem -Force | Out-Null
Copy-Item C:\Windows\System32\drivers S:\drivers -Recurse
$sorteio = [Random]::new(7)
$bloco = [byte[]]::new(100MB)
foreach ($i in 1..5) { $sorteio.NextBytes($bloco); [IO.File]::WriteAllBytes("S:\grande$i.bin", $bloco) }
Remove-Item S:\grande2.bin, S:\grande4.bin
$esperado = Resumos 'S:\'
Write-Host "$($esperado.Count) arquivos"
$base = @('backup', '--disco', "$n", '--para')

Passo 'Criptografia no meio do caminho'
Proteger 'S' -tudo
manage-bde -pause S: | Out-Null
Exigir ((Estado 'S') -like '4/*') "criptografia em pausa: $(Estado 'S')"
$s = Rodar 0 @('discos')
Exigir ($s -match 'em andamento') 'o arca discos avisa'
$s = Rodar 1 ($base + $imagens, '--sim', '--sem-criptografia')
Exigir ($s -match 'ainda') 'recusa enquanto nao termina'
manage-bde -resume S: | Out-Null
Esperar-Estado 'S' '1/1'
Exigir ((Assinatura 'S') -eq '-FVE-FS-') 'no disco, a particao esta cifrada'

Passo 'Sem o aceite, nada e feito'
$s = Rodar 0 @('discos')
Exigir ($s -match 'BitLocker +S:') 'o arca discos mostra o BitLocker'
$s = Rodar 1 ($base + $imagens, '--sim')
Exigir ($s -match '--sem-criptografia') 'o --sim nao vale como aceite'
$s = Rodar 4 ($base + $imagens) 'sim'
Exigir ($s -match 'SEM criptografia') 'o aviso aparece'
Exigir ($s -match 'destino .+ tem BitLocker') 'o destino sem protecao e apontado'
Rodar 4 ($base + $imagens) 'sem criptografia', 'nao' | Out-Null
Exigir (@(Get-ChildItem $imagens).Count -eq 0) 'nenhum arquivo ficou'

Passo 'Destino protegido'
$t = Disco 'destino.vhdx' 4096
New-Partition -DiskNumber $t -UseMaximumSize -DriveLetter T | Format-Volume -FileSystem NTFS -Force | Out-Null
Proteger 'T'
Esperar-Estado 'T' '1/1'

Passo 'Backup'
function Protetores { (Get-BitLockerVolume S:).KeyProtector.KeyProtectorId -join ' ' }
$protetores = Protetores
$antes = Sombras
$s = Rodar 0 ($base + 'T:\', '--nome', 'prova') 'sem criptografia', 'sim'
Exigir ($s -match 'APROVADA') 'imagem aprovada'
Exigir ($s -match 'destino .+ protegido pelo BitLocker') 'o destino protegido e reconhecido'
Exigir ((Estado 'S') -eq '1/1' -and (Protetores) -eq $protetores) 'o BitLocker da origem nao mudou'
Exigir ((Sombras) -eq $antes) 'nenhuma foto sobrou'
$imagem = 'T:\prova.vhdx.zst'
$ficha = Get-Content T:\prova.ficha.txt -Raw
Exigir ($ficha -match 'origem_protegida = true') 'a ficha diz que a origem era protegida'

Passo 'Protecao suspensa'
manage-bde -protectors -disable S: | Out-Null
Exigir ((Estado 'S') -eq '1/0') 'cifrado, com a protecao suspensa'
$s = Rodar 0 @('discos')
Exigir ($s -match 'suspensa') 'o arca discos avisa'
Rodar 1 ($base + $imagens, '--sim') | Out-Null
manage-bde -protectors -enable S: | Out-Null

Passo 'Volume travado'
manage-bde -lock S: -ForceDismount | Out-Null
$s = Rodar 0 @('discos')
Exigir ($s -match 'travada') 'o arca discos avisa'
$s = Rodar 1 ($base + $imagens, '--sim', '--sem-criptografia')
Exigir ($s -match 'travada') 'recusa volume travado'

Passo 'Volume protegido que nao e NTFS'
$u = Disco 'exfat.vhdx' 512
New-Partition -DiskNumber $u -UseMaximumSize -DriveLetter U | Format-Volume -FileSystem exFAT -Force | Out-Null
Proteger 'U'
Esperar-Estado 'U' '1/1'
Write-Host "setor de boot: $(Assinatura 'U')"
$s = Rodar 1 @('backup', '--disco', "$u", '--para', $imagens, '--sim', '--sem-criptografia')
Exigir ($s -match 'NTFS') 'recusa'
Exigir (@(Get-ChildItem $imagens).Count -eq 0) 'nenhuma recusa deixou arquivo'

Passo 'A imagem abre no Windows sem BitLocker'
Rodar 0 @('descompactar', $imagem, '--para', $imagens) | Out-Null
$vhdx = Join-Path $imagens 'prova.vhdx'
# A imagem tem os mesmos identificadores do disco de origem; os dois nao podem
# estar ligados ao mesmo tempo.
Dismount-DiskImage (Join-Path $Trabalho 'origem.vhdx') | Out-Null
$n = Montar $vhdx ReadOnly
Get-Partition -DiskNumber $n | Where-Object Size -eq 2GB | Add-PartitionAccessPath -AccessPath 'S:\'
Exigir ((Assinatura 'S') -eq 'NTFS    ') 'na imagem, a particao e NTFS comum'
Exigir ((Estado 'S') -eq '0/0') 'o Windows nao ve BitLocker na imagem'
$encontrado = Resumos 'S:\'
Exigir ($encontrado.Count -eq $esperado.Count) "$($esperado.Count) arquivos na imagem"
$diferentes = @($esperado.Keys | Where-Object { $encontrado[$_] -ne $esperado[$_] })
Exigir ($diferentes.Count -eq 0) "todos iguais aos da origem $($diferentes | Select-Object -First 5)"
chkdsk S: | Out-Host
Exigir ($LASTEXITCODE -eq 0) 'chkdsk nao achou erro'
Dismount-DiskImage $vhdx | Out-Null

Write-Host "`nTUDO CERTO (BitLocker)" -ForegroundColor Green
