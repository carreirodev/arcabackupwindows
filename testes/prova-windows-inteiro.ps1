# Prova com um Windows inteiro, numa maquina virtual:
#
#   1. instala um Windows Server num disco virtual e liga o BitLocker nele;
#   2. desliga a maquina da tomada no meio de um backup do disco em uso;
#   3. faz o backup de novo, ate o fim;
#   4. inicia o Windows da imagem noutra maquina virtual, sem o BitLocker.
#
# So mexe em discos e maquinas virtuais que ele mesmo cria. Foi feito para a
# maquina descartavel do GitHub, com o Windows PowerShell 5.1 e o Hyper-V. O
# Windows instalado e a versao de avaliacao gratuita da Microsoft. Nada tem rede.
#
#   testes\prova-windows-inteiro.ps1 -Arca arca.exe -Iso server.iso -Trabalho D:\prova

param(
    [Parameter(Mandatory)] [string] $Arca,
    [Parameter(Mandatory)] [string] $Iso,
    [Parameter(Mandatory)] [string] $Trabalho
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$Arca = (Resolve-Path $Arca).Path
$Iso = (Resolve-Path $Iso).Path
if (Test-Path $Trabalho) { throw "$Trabalho ja existe" }
foreach ($l in 'S', 'T', 'W') { if (Test-Path "${l}:\") { throw "a letra ${l}: esta em uso" } }
New-Item -ItemType Directory $Trabalho | Out-Null
$origem = Join-Path $Trabalho 'origem.vhdx'
$destino = Join-Path $Trabalho 'destino.vhdx'

. $PSScriptRoot\comum.ps1

# Vale so para as maquinas desta prova, que somem no fim.
$senha = 'Aa1' + [Guid]::NewGuid().ToString('N')
$credencial = [pscredential]::new('Administrator', (ConvertTo-SecureString $senha -AsPlainText -Force))
$marca = [Guid]::NewGuid().ToString()

function Dentro($vm, [scriptblock] $bloco, $argumentos = @()) {
    Invoke-Command -VMName $vm -Credential $credencial -ScriptBlock $bloco -ArgumentList $argumentos
}
function Esperar-Windows($vm, $minutos) {
    $relogio = [Diagnostics.Stopwatch]::StartNew()
    while ($relogio.Elapsed.TotalMinutes -lt $minutos) {
        try {
            $nome = Dentro $vm { (Get-CimInstance Win32_OperatingSystem).Caption }
            if ($nome) {
                Write-Host "$vm respondeu em $([int]$relogio.Elapsed.TotalSeconds) s: $nome"
                return
            }
        } catch { }
        Start-Sleep 5
    }
    throw "FALHOU: o Windows de $vm nao respondeu em $minutos minutos"
}
function Criar-Maquina($nome, $disco) {
    $vm = New-VM -Name $nome -Generation 2 -MemoryStartupBytes 4GB -VHDPath $disco -Path $Trabalho
    Set-VM -VM $vm -ProcessorCount 4 -StaticMemory -CheckpointType Disabled -AutomaticStopAction TurnOff
    Get-VMNetworkAdapter -VM $vm | Remove-VMNetworkAdapter
    Exigir (@(Get-VMNetworkAdapter -VM $vm).Count -eq 0) "$nome nao tem placa de rede"
    return $vm
}

Passo 'Instalar o Windows num disco virtual'
New-VHD -Path $origem -SizeBytes 24GB -Dynamic | Out-Null
$n = (Mount-VHD $origem -Passthru).DiskNumber
Initialize-Disk $n -PartitionStyle GPT
Get-Partition -DiskNumber $n -ErrorAction SilentlyContinue | Remove-Partition -Confirm:$false
New-Partition -DiskNumber $n -Size 260MB -GptType '{c12a7328-f81f-11d2-ba4b-00a0c93ec93b}' -DriveLetter S |
    Format-Volume -FileSystem FAT32 -Force | Out-Null
New-Partition -DiskNumber $n -Size 16MB -GptType '{e3c9e316-0b5c-4db8-817d-f92df00215ae}' | Out-Null
New-Partition -DiskNumber $n -UseMaximumSize -DriveLetter W | Format-Volume -FileSystem NTFS -Force | Out-Null
$midia = (Mount-DiskImage $Iso -PassThru | Get-Volume).DriveLetter
$wim = "${midia}:\sources\install.wim"
$edicoes = Get-WindowsImage -ImagePath $wim
$edicoes | Format-Table ImageIndex, ImageName | Out-Host
$edicao = @($edicoes | Where-Object ImageName -notmatch 'Desktop')[0]
Expand-WindowsImage -ImagePath $wim -Index $edicao.ImageIndex -ApplyPath W:\ | Out-Null
Dismount-DiskImage $Iso | Out-Null
Enable-WindowsOptionalFeature -Path W:\ -FeatureName BitLocker -All | Out-Null
bcdboot W:\Windows /s S: /f UEFI | Out-Host
Exigir ($LASTEXITCODE -eq 0) 'inicializacao instalada'
New-Item -ItemType Directory W:\Windows\Panther -Force | Out-Null
@"
<?xml version="1.0" encoding="utf-8"?>
<unattend xmlns="urn:schemas-microsoft-com:unattend">
  <settings pass="oobeSystem">
    <component name="Microsoft-Windows-International-Core" processorArchitecture="amd64" publicKeyToken="31bf3856ad364e35" language="neutral" versionScope="nonSxS">
      <InputLocale>en-US</InputLocale>
      <SystemLocale>en-US</SystemLocale>
      <UILanguage>en-US</UILanguage>
      <UserLocale>en-US</UserLocale>
    </component>
    <component name="Microsoft-Windows-Shell-Setup" processorArchitecture="amd64" publicKeyToken="31bf3856ad364e35" language="neutral" versionScope="nonSxS">
      <OOBE><HideEULAPage>true</HideEULAPage></OOBE>
      <UserAccounts>
        <AdministratorPassword><Value>$senha</Value><PlainText>true</PlainText></AdministratorPassword>
      </UserAccounts>
    </component>
  </settings>
</unattend>
"@ | Set-Content W:\Windows\Panther\unattend.xml -Encoding UTF8
New-Item -ItemType Directory W:\arca | Out-Null
Copy-Item $Arca W:\arca\arca.exe
Set-Content W:\arca\marca.txt $marca
# Conteudo que nao comprime, para a copia durar.
$sorteio = [Random]::new(7)
$bloco = New-Object byte[] 100MB
$f = [IO.File]::Create('W:\arca\grande.bin')
foreach ($i in 1..40) { $sorteio.NextBytes($bloco); $f.Write($bloco, 0, $bloco.Length) }
$f.Close()
Dismount-VHD $origem

New-VHD -Path $destino -SizeBytes 60GB -Dynamic | Out-Null
$n = (Mount-VHD $destino -Passthru).DiskNumber
Initialize-Disk $n -PartitionStyle GPT
New-Partition -DiskNumber $n -UseMaximumSize -DriveLetter T |
    Format-Volume -FileSystem NTFS -NewFileSystemLabel Destino -Force | Out-Null
Dismount-VHD $destino

Passo 'Primeiro inicio, com TPM'
$vm = Criar-Maquina 'ArcaProva' $origem
Add-VMHardDiskDrive -VM $vm -Path $destino
Set-VMKeyProtector -VM $vm -NewLocalKeyProtector
Enable-VMTPM -VM $vm
Start-VM -VM $vm
Esperar-Windows 'ArcaProva' 15
# O Windows Server deixa desligado um segundo disco que nunca viu.
$ligarDestino = {
    $n = (Get-Disk | Where-Object IsBoot -eq $false).Number
    if ((Get-Disk $n).IsOffline) { Set-Disk $n -IsOffline $false }
    if ((Get-Disk $n).IsReadOnly) { Set-Disk $n -IsReadOnly $false }
    $p = Get-Partition -DiskNumber $n | Where-Object Type -eq 'Basic'
    if ($p.DriveLetter -ne 'E') { $p | Set-Partition -NewDriveLetter E }
}
Dentro 'ArcaProva' $ligarDestino

Passo 'BitLocker no disco do Windows'
$estado = {
    $v = Get-CimInstance -Namespace root/CIMV2/Security/MicrosoftVolumeEncryption Win32_EncryptableVolume |
        Where-Object DriveLetter -eq 'C:'
    "$($v.ConversionStatus)/$($v.ProtectionStatus)"
}
# Logo depois de instalado, o Windows diz que o TPM esta pronto, mas ainda nao
# tomou posse dele, e o BitLocker recusa.
foreach ($i in 1..3) {
    $tpm = Dentro 'ArcaProva' {
        $ErrorActionPreference = 'Continue'
        $texto = ''
        if (-not (Get-Tpm).TpmOwned) { $texto = Initialize-Tpm 2>&1 | Out-String }
        $t = Get-Tpm
        [pscustomobject]@{ Texto = $texto; Pronto = $t.TpmReady -and $t.TpmOwned }
    }
    Write-Host "TPM pronto e com dono: $($tpm.Pronto) $($tpm.Texto)"
    if ($tpm.Pronto) { break }
    Stop-VM -Name 'ArcaProva' -Force
    Start-VM -Name 'ArcaProva'
    Esperar-Windows 'ArcaProva' 10
    Dentro 'ArcaProva' $ligarDestino
}
Exigir $tpm.Pronto 'TPM pronto e com dono'
$bde = Dentro 'ArcaProva' {
    $ErrorActionPreference = 'Continue'
    $texto = manage-bde -protectors -add C: -tpm 2>&1 | Out-String
    if (-not $LASTEXITCODE) {
        $texto += manage-bde -on C: -RecoveryPassword -UsedSpaceOnly -SkipHardwareTest 2>&1 | Out-String
    }
    [pscustomobject]@{ Texto = $texto; Codigo = $LASTEXITCODE }
}
# A chave de recuperacao nao aparece, nem sendo de um disco descartavel.
Write-Host ($bde.Texto -replace '\d{6}(-\d{6})+', '(chave)')
Exigir ($bde.Codigo -eq 0) 'o Windows aceitou ligar o BitLocker'
$fim = (Get-Date).AddMinutes(15)
while ((Dentro 'ArcaProva' $estado) -ne '1/1' -and (Get-Date) -lt $fim) { Start-Sleep 5 }
Write-Host "estado do BitLocker: $(Dentro 'ArcaProva' $estado)"
Exigir ((Dentro 'ArcaProva' $estado) -eq '1/1') 'C: cifrado, com a protecao ligada'

# O que o Arca escreve sai em UTF-8; aqui so interessa o texto sem acento.
$chamarArca = {
    param($argumentos)
    $ErrorActionPreference = 'Continue'
    # Sem janela, como aqui, o Windows pode recusar a troca. Nao faz falta.
    try { [Console]::OutputEncoding = [Text.Encoding]::UTF8 } catch { }
    $lista = [string[]] $argumentos
    $saida = '' | & C:\arca\arca.exe @lista 2>&1 | ForEach-Object { "$_" }
    [pscustomobject]@{ Codigo = $LASTEXITCODE; Saida = $saida -join "`n" }
}
function Arca-Dentro([int] $esperado, [string[]] $argumentos) {
    Write-Host "> arca $($argumentos -join ' ')"
    $r = Dentro 'ArcaProva' $chamarArca (, $argumentos)
    Write-Host $r.Saida
    Exigir ($r.Codigo -eq $esperado) "codigo de saida $esperado"
    return $r.Saida
}
$s = Arca-Dentro 0 @('discos')
Exigir ($s -match 'BitLocker +C:') 'o arca discos mostra o BitLocker'
$s = Arca-Dentro 1 @('backup', '--para', 'E:\', '--sim')
Exigir ($s -match '--sem-criptografia') 'sem o aceite, recusa'

Passo 'Falta de luz no meio da copia'
$gravado = Dentro 'ArcaProva' {
    # Pelo WMI, o programa continua quando esta conexao acaba.
    $linha = 'C:\arca\arca.exe backup --para E:\ --nome queda --sim --sem-criptografia'
    $null = Invoke-CimMethod Win32_Process -MethodName Create -Arguments @{ CommandLine = $linha }
    $fim = (Get-Date).AddMinutes(5)
    $n = 0
    while ($n -lt 500MB -and (Get-Date) -lt $fim) {
        Start-Sleep -Milliseconds 100
        try {
            $f = [IO.File]::Open('E:\queda.vhdx.zst.parcial', 'Open', 'Read', 'ReadWrite')
            $n = $f.Length
            $f.Close()
        } catch { }
    }
    $n
}
Stop-VM -Name 'ArcaProva' -TurnOff -Force
Write-Host "desligada da tomada com $([int]($gravado / 1MB)) MB gravados"
Exigir ($gravado -ge 500MB) 'a copia estava em andamento'
Start-VM -Name 'ArcaProva'
Esperar-Windows 'ArcaProva' 10
Dentro 'ArcaProva' $ligarDestino
$nomes = @(Dentro 'ArcaProva' { Get-ChildItem E:\ -File | ForEach-Object Name })
Write-Host "no destino: $($nomes -join ', ')"
Exigir (@($nomes | Where-Object { $_ -notlike '*.parcial' }).Count -eq 0) 'nao ha arquivo com cara de imagem pronta'
Exigir ((Dentro 'ArcaProva' { @(Get-CimInstance Win32_ShadowCopy).Count }) -eq 0) 'nenhuma foto sobrou'

Passo 'O backup seguinte'
$s = Arca-Dentro 0 @('backup', '--para', 'E:\', '--nome', 'prova', '--sim', '--sem-criptografia')
Exigir ($s -match 'APROVADA') 'imagem aprovada'
if ($nomes.Count) { Exigir ($s -match 'interrompido') 'o Arca aponta o que sobrou' }
Exigir ((Dentro 'ArcaProva' $estado) -eq '1/1') 'o BitLocker da origem nao mudou'
Stop-VM -Name 'ArcaProva' -Force

Passo 'O Windows da imagem inicia, sem BitLocker'
$n = (Mount-VHD $destino -ReadOnly -Passthru).DiskNumber
Start-Sleep 5 # A letra pode aparecer sozinha, um pouco depois.
$p = Get-Partition -DiskNumber $n | Where-Object Type -eq 'Basic'
if (-not $p.DriveLetter) { $p | Add-PartitionAccessPath -AccessPath 'T:\' }
$letra = (Get-Partition -DiskNumber $n | Where-Object Type -eq 'Basic').DriveLetter
$copia = Join-Path $Trabalho 'copia'
New-Item -ItemType Directory $copia | Out-Null
Rodar 0 @('descompactar', "${letra}:\prova.vhdx.zst", '--para', $copia) | Out-Null
Dismount-VHD $destino
$vm = Criar-Maquina 'ArcaCopia' (Join-Path $copia 'prova.vhdx')
Start-VM -VM $vm
Esperar-Windows 'ArcaCopia' 15
Exigir ((Dentro 'ArcaCopia' { Get-Content C:\arca\marca.txt }) -eq $marca) 'e o Windows que foi copiado'
Exigir ((Dentro 'ArcaCopia' $estado) -eq '0/0') 'o disco dele nao tem BitLocker'
$r = Dentro 'ArcaCopia' { "$(Repair-Volume -DriveLetter C -Scan)" }
Exigir ($r -eq 'NoErrorsFound') "o Windows examinou o C: dele: $r"
Stop-VM -Name 'ArcaCopia' -TurnOff -Force

Write-Host "`nTUDO CERTO (Windows inteiro)" -ForegroundColor Green
