# Testa o roteiro iniciar-imagem.ps1 numa maquina com Hyper-V: cria a maquina
# virtual, confere que ela nao tem rede, deixa ligar, apaga e confere que a
# imagem nao mudou. O disco usado e vazio, entao nenhum Windows inicia aqui.

param(
    [Parameter(Mandatory)] [string] $DiscoVazio,
    [Parameter(Mandatory)] [string] $Trabalho
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$roteiro = Join-Path $PSScriptRoot 'iniciar-imagem.ps1'
$DiscoVazio = (Resolve-Path $DiscoVazio).Path
New-Item -ItemType Directory $Trabalho | Out-Null
$imagem = Join-Path $Trabalho 'Imagem de teste.vhdx'
$pasta = Join-Path $Trabalho 'vm'

function Exigir($condicao, $t) {
    if (-not $condicao) { throw "FALHOU: $t" }
    Write-Host "ok: $t"
}
function Roteiro([int] $esperado, [string[]] $argumentos) {
    & powershell -NoProfile -ExecutionPolicy Bypass -File $roteiro @argumentos | Out-Host
    Exigir ($LASTEXITCODE -eq $esperado) "codigo de saida $esperado"
    $global:LASTEXITCODE = 0
}

& $DiscoVazio $imagem 6 512
Exigir ($LASTEXITCODE -eq 0) 'imagem de teste criada'
$antes = (Get-FileHash $imagem).Hash

$ligado = (Get-Command New-VM -ErrorAction SilentlyContinue) -and
    (Get-Service vmms -ErrorAction SilentlyContinue | Where-Object Status -eq 'Running')
if (-not $ligado) {
    Roteiro 1 '-Imagem', $imagem, '-Pasta', $pasta, '-SemJanela'
    Exigir (-not (Test-Path $pasta)) 'sem Hyper-V, nada e criado'
    Write-Host '::warning::Sem Hyper-V nesta maquina: so a recusa foi testada.'
    exit 0
}

Roteiro 1 '-Apagar', '-Pasta', $pasta
Roteiro 1 '-Imagem', (Join-Path $Trabalho 'nao existe.vhdx'), '-Pasta', $pasta, '-SemJanela'
Exigir (-not (Test-Path $pasta)) 'as recusas nao criam nada'

Roteiro 0 '-Imagem', $imagem, '-Pasta', $pasta, '-SemJanela'
$vm = Get-VM ArcaTeste
Exigir ($vm.State -eq 'Running') 'a maquina virtual ligou'
Exigir (@(Get-VMNetworkAdapter -VM $vm).Count -eq 0) 'nao tem placa de rede'
Exigir ((Get-VHD (Get-VMHardDiskDrive -VM $vm).Path).ParentPath -eq $imagem) 'o disco dela fica por cima da imagem'
Exigir (Get-Item $imagem).IsReadOnly 'a imagem esta protegida contra gravacao'
Start-Sleep 20
Roteiro 1 '-Imagem', $imagem, '-Pasta', $pasta, '-SemJanela'
Exigir ((Get-VM ArcaTeste).State -eq 'Running') 'repetir o comando nao mexe na que ja existe'

Roteiro 0 '-Apagar', '-Pasta', $pasta
Exigir (-not (Get-VM | Where-Object Name -eq ArcaTeste)) 'a maquina virtual sumiu'
Exigir (-not (Test-Path $pasta)) 'a pasta de teste sumiu'
Exigir (-not (Get-Item $imagem).IsReadOnly) 'a imagem voltou a aceitar gravacao'
Exigir ((Get-FileHash $imagem).Hash -eq $antes) 'a imagem nao mudou'
Write-Host "`nTUDO CERTO"
