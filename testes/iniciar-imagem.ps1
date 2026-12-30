# Inicia o Windows de uma imagem do Arca numa maquina virtual, sem rede e sem
# alterar a imagem. Tudo que a maquina virtual grava vai para outro arquivo, na
# pasta de teste.
#
# Precisa de terminal de administrador e do Hyper-V ligado (Windows Pro).
#
#   powershell -ExecutionPolicy Bypass -File iniciar-imagem.ps1 -Imagem "D:\Arca\x.vhdx"
#   powershell -ExecutionPolicy Bypass -File iniciar-imagem.ps1 -Apagar

param(
    [string] $Imagem,
    [string] $Pasta = 'C:\ArcaTeste',
    [switch] $Apagar,
    # Para o teste automatico: nao abre a janela.
    [switch] $SemJanela
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$nome = 'ArcaTeste'
$anotacao = Join-Path $Pasta 'imagem.txt'
$livreMinimo = 20GB

function Parar($t) { Write-Host "`nNao deu certo. $t" -ForegroundColor Yellow; exit 1 }

$eu = [Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()
if (-not $eu.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    Parar 'Abra o Terminal como administrador e repita o comando.'
}
if (-not (Get-Command New-VM -ErrorAction SilentlyContinue) -or
    -not (Get-Service vmms -ErrorAction SilentlyContinue | Where-Object Status -eq 'Running')) {
    Parar 'O Hyper-V nao esta ligado, ou falta reiniciar o computador depois de ligar.'
}
$vm = Get-VM | Where-Object Name -eq $nome

if ($Apagar) {
    # So apaga o que este roteiro criou: a pasta tem que ter a anotacao dele.
    if (-not (Test-Path -LiteralPath $anotacao)) { Parar "Nao ha teste do Arca em $Pasta." }
    if ($vm) {
        if ($vm.State -ne 'Off') { Stop-VM -VM $vm -TurnOff -Force }
        Remove-VM -VM $vm -Force
    }
    $original = Get-Item -LiteralPath (Get-Content -LiteralPath $anotacao -Encoding UTF8) -ErrorAction SilentlyContinue
    Remove-Item -LiteralPath $Pasta -Recurse -Force
    if ($original) { $original.IsReadOnly = $false }
    Write-Host 'A maquina virtual de teste foi apagada. A imagem ficou onde estava.'
    exit 0
}

if (-not $Imagem) { Parar 'Falta dizer qual imagem iniciar, com -Imagem.' }
$arquivo = Get-Item -LiteralPath $Imagem -ErrorAction SilentlyContinue
if (-not $arquivo) { Parar "Nao achei o arquivo $Imagem." }
if ($arquivo.Extension -ne '.vhdx') {
    Parar 'Use o arquivo com final .vhdx. Da imagem comprimida, ele sai com: arca descompactar'
}
if ($vm) { Parar "Ja existe uma maquina virtual chamada $nome. Apague a anterior com -Apagar." }
if (Test-Path -LiteralPath $Pasta) { Parar "A pasta $Pasta ja existe. Nada foi alterado." }
$livre = (Get-PSDrive (Split-Path $Pasta -Qualifier).TrimEnd(':')).Free
if ($livre -lt $livreMinimo) {
    Parar "Ha so $([int]($livre / 1GB)) GB livres para a pasta $Pasta. Sao precisos $($livreMinimo / 1GB) GB."
}

New-Item -ItemType Directory $Pasta | Out-Null
Set-Content -LiteralPath $anotacao -Value $arquivo.FullName -Encoding UTF8
$iniciou = $false
try {
    # Trava a mais: nem por engano alguem grava na imagem durante o teste.
    $arquivo.IsReadOnly = $true

    $disco = Join-Path $Pasta 'teste.vhdx'
    New-VHD -Path $disco -ParentPath $arquivo.FullName -Differencing | Out-Null
    $vm = New-VM -Name $nome -Generation 2 -MemoryStartupBytes 4GB -VHDPath $disco -Path $Pasta
    Set-VM -VM $vm -ProcessorCount 2 -StaticMemory -CheckpointType Disabled -AutomaticCheckpointsEnabled $false `
        -AutomaticStartAction Nothing -AutomaticStopAction TurnOff
    # O teste e se a imagem inicia, e nao se o Hyper-V confia na assinatura dela.
    Set-VMFirmware -VM $vm -EnableSecureBoot Off

    # Sem rede: esta copia tem as mesmas contas do computador, e o OneDrive dela
    # poderia apagar da nuvem o que e mais novo que a imagem.
    Get-VMNetworkAdapter -VM $vm | Remove-VMNetworkAdapter
    $placas = @(Get-VMNetworkAdapter -VM $vm).Count
    if ($placas -ne 0) { throw "a maquina virtual ficou com $placas placa(s) de rede" }
    $discos = @(Get-VMHardDiskDrive -VM $vm)
    if ($discos.Count -ne 1 -or $discos[0].Path -ne $disco) { throw 'a maquina virtual nao usa so o disco de teste' }

    Start-VM -VM $vm
    $iniciou = $true
} catch {
    Write-Host "`nNao deu certo. $($_.Exception.Message)" -ForegroundColor Yellow
    Write-Host 'Desfazendo o que foi criado.'
} finally {
    if (-not $iniciou) {
        Get-VM | Where-Object Name -eq $nome | ForEach-Object {
            if ($_.State -ne 'Off') { Stop-VM -VM $_ -TurnOff -Force }
            Remove-VM -VM $_ -Force
        }
        Remove-Item -LiteralPath $Pasta -Recurse -Force
        $arquivo.IsReadOnly = $false
    }
}
if (-not $iniciou) { exit 1 }

Write-Host "A maquina virtual $nome esta ligada, sem rede. A imagem nao e alterada."
Write-Host 'O primeiro inicio pode levar varios minutos e reiniciar sozinho.'
if (-not $SemJanela) { Start-Process vmconnect.exe -ArgumentList 'localhost', $nome }
exit 0
