# Prova de ponta a ponta num Windows de verdade.
#
# So mexe em discos virtuais que ele mesmo cria, dentro da pasta de trabalho.
# Foi feito para a maquina descartavel do GitHub. Para rodar em outro lugar:
# terminal de administrador, uns 20 GB livres, e as letras S: e T: sem uso.
#
#   testes\prova-windows.ps1 -Arca arca.exe -DiscoVazio disco_vazio.exe -Trabalho C:\prova -Setor 512

param(
    [Parameter(Mandatory)] [string] $Arca,
    [Parameter(Mandatory)] [string] $DiscoVazio,
    [Parameter(Mandatory)] [string] $Trabalho,
    [ValidateSet(512, 4096)] [int] $Setor = 512
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$Arca = (Resolve-Path $Arca).Path
$DiscoVazio = (Resolve-Path $DiscoVazio).Path
if (Test-Path $Trabalho) { throw "$Trabalho ja existe" }
foreach ($l in 'S', 'T') { if (Test-Path "${l}:\") { throw "a letra ${l}: esta em uso" } }
New-Item -ItemType Directory $Trabalho | Out-Null
$origem = Join-Path $Trabalho 'origem.vhdx'
$imagens = Join-Path $Trabalho 'imagens'
New-Item -ItemType Directory $imagens | Out-Null

function Passo($t) { Write-Host "`n=== $t" -ForegroundColor Cyan }
function Exigir($condicao, $t) {
    if (-not $condicao) { throw "FALHOU: $t" }
    Write-Host "ok: $t"
}
function Rodar([int] $esperado, [string[]] $argumentos) {
    Write-Host "> arca $($argumentos -join ' ')"
    & $Arca @argumentos 2>&1 | ForEach-Object { "$_" } | Tee-Object -Variable saida | Out-Host
    Exigir ($LASTEXITCODE -eq $esperado) "codigo de saida $esperado"
    # Sem isto, o codigo do arca viraria o codigo do script.
    $global:LASTEXITCODE = 0
    return ($saida -join "`n")
}
function Sombras { @(Get-CimInstance Win32_ShadowCopy).Count }
function Resumos($raiz) {
    $r = @{}
    Get-ChildItem $raiz -Recurse -File | ForEach-Object {
        $r[$_.FullName.Substring($raiz.Length)] = (Get-FileHash $_.FullName).Hash
    }
    return $r
}
function Montar($arquivo, $acesso) {
    $d = Mount-DiskImage $arquivo -Access $acesso -StorageType VHDX -NoDriveLetter -PassThru
    return (Get-DiskImage -DevicePath $d.DevicePath).Number
}

Passo "Disco de origem, setor de $Setor"
if ($Setor -eq 512) {
    # Criado pelo Windows, para o teste nao depender do VHDX do Arca.
    "create vdisk file=`"$origem`" maximum=6144 type=expandable" | diskpart | Out-Host
} else {
    # O diskpart nao cria disco de 4096. O Windows aceitar este ja e um teste.
    & $DiscoVazio $origem 6 4096
}
$n = Montar $origem ReadWrite
Initialize-Disk $n -PartitionStyle GPT
Get-Partition -DiskNumber $n -ErrorAction SilentlyContinue | Remove-Partition -Confirm:$false
$efi = New-Partition -DiskNumber $n -Size 260MB -GptType '{c12a7328-f81f-11d2-ba4b-00a0c93ec93b}'
$efi | Format-Volume -FileSystem FAT32 -Force | Out-Null
New-Partition -DiskNumber $n -Size 16MB -GptType '{e3c9e316-0b5c-4db8-817d-f92df00215ae}' | Out-Null
New-Partition -DiskNumber $n -Size 5GB -DriveLetter S |
    Format-Volume -FileSystem NTFS -NewFileSystemLabel Origem -Force | Out-Null
$rec = New-Partition -DiskNumber $n -Size 300MB -GptType '{de94bba4-06d1-4d40-a16a-bfd50179d6ac}'
$rec | Format-Volume -FileSystem NTFS -NewFileSystemLabel Recuperacao -Force | Out-Null
Exigir ((Get-Disk $n).LogicalSectorSize -eq $Setor) "o Windows ve setor de $Setor"

Passo 'Arquivos: grandes, fragmentados, pequenos e comprimidos'
$sorteio = [Random]::new(7)
$bloco = [byte[]]::new(1MB)
foreach ($i in 1..6) {
    $f = [IO.File]::Create("S:\grande$i.bin")
    foreach ($j in 1..150) { $sorteio.NextBytes($bloco); $f.Write($bloco, 0, $bloco.Length) }
    $f.Close()
}
New-Item -ItemType Directory S:\muitos | Out-Null
foreach ($i in 1..4000) {
    $p = [byte[]]::new($sorteio.Next(1, 20000)); $sorteio.NextBytes($p)
    [IO.File]::WriteAllBytes("S:\muitos\$i.bin", $p)
}
foreach ($i in 1..4000) { if ($i % 3) { Remove-Item "S:\muitos\$i.bin" } }
Copy-Item C:\Windows\System32\drivers S:\drivers -Recurse
Copy-Item C:\Windows\System32\*.dll S:\ -ErrorAction SilentlyContinue
if ($Setor -eq 512) { compact /c /s:S:\drivers | Out-Null }
$esperado = Resumos 'S:\'
Write-Host "$($esperado.Count) arquivos"

Passo 'arca discos'
$saida = Rodar 0 @('discos')
Exigir ($saida -match "Disco ${n}:") 'o disco de teste aparece'
Exigir ($saida -match 'disco do Windows') 'o disco do Windows esta marcado'

Passo 'Recusas'
New-Item -ItemType Directory S:\destino | Out-Null
$s = Rodar 1 @('backup', '--disco', "$n", '--para', 'S:\destino', '--sim')
Exigir ($s -match 'mesmo disco') 'destino no mesmo disco'
Remove-Item S:\destino
$fat = Join-Path $Trabalho 'fat.vhdx'
"create vdisk file=`"$fat`" maximum=512 type=expandable" | diskpart | Out-Null
$m = Montar $fat ReadWrite
Initialize-Disk $m -PartitionStyle MBR
New-Partition -DiskNumber $m -UseMaximumSize -DriveLetter T | Format-Volume -FileSystem FAT32 -Force | Out-Null
$s = Rodar 1 @('backup', '--disco', "$n", '--para', 'T:\', '--sim')
Exigir ($s -match 'FAT32') 'destino em FAT32'
$s = Rodar 1 @('backup', '--disco', "$m", '--para', $imagens, '--sim')
Exigir ($s -match 'GPT') 'disco MBR'
$s = Rodar 1 @('backup', '--disco', "$n", '--para', '\\localhost\C$\Windows', '--sim')
Exigir ($s -match 'rede') 'destino em rede'
Dismount-DiskImage $fat | Out-Null
Exigir (@(Get-ChildItem $imagens).Count -eq 0) 'nenhuma recusa deixou arquivo'

Passo 'Backup com um arquivo aberto em uso exclusivo'
$antes = Sombras
$preso = [IO.File]::Open('S:\grande1.bin', 'Open', 'ReadWrite', 'None')
try {
    Rodar 0 @('backup', '--disco', "$n", '--para', $imagens, '--nome', 'prova', '--sim') | Out-Null
} finally { $preso.Close() }
$imagem = Join-Path $imagens 'prova.vhdx.zst'
$nomes = (Get-ChildItem $imagens).Name | Sort-Object
Exigir (($nomes -join ' ') -eq 'prova.ficha.txt prova.vhdx.zst') 'so a imagem e a ficha'
Exigir ((Sombras) -eq $antes) 'nenhuma foto sobrou'
$ficha = Get-Content (Join-Path $imagens 'prova.ficha.txt') -Raw
Write-Host $ficha
$hash = (Get-FileHash $imagem).Hash.ToLower()
Exigir ($ficha -match $hash) 'o SHA-256 da ficha e o do Get-FileHash'
Rodar 1 @('backup', '--disco', "$n", '--para', $imagens, '--nome', 'prova', '--sim') | Out-Null
Exigir ((Get-FileHash $imagem).Hash.ToLower() -eq $hash) 'a imagem existente nao foi tocada'

Passo 'Programa morto no meio da copia'
$p = Start-Process $Arca -ArgumentList 'backup', '--disco', $n, '--para', "`"$imagens`"", '--nome', 'morto', '--sim' -PassThru -WindowStyle Hidden
$parcial = Join-Path $imagens 'morto.vhdx.zst.parcial'
$fim = (Get-Date).AddMinutes(2)
while (-not (Test-Path $parcial) -and (Get-Date) -lt $fim) { Start-Sleep -Milliseconds 20 }
Exigir ((Sombras) -gt $antes) 'havia uma foto durante a copia'
Stop-Process $p -Force
$p.WaitForExit()
Exigir (-not (Test-Path (Join-Path $imagens 'morto.vhdx.zst'))) 'nao ha arquivo com cara de imagem pronta'
$relogio = [Diagnostics.Stopwatch]::StartNew()
while ((Sombras) -ne $antes -and $relogio.Elapsed.TotalMinutes -lt 15) { Start-Sleep 2 }
Exigir ((Sombras) -eq $antes) "o Windows apagou a foto sozinho em $([int]$relogio.Elapsed.TotalSeconds) s"
Remove-Item $parcial -ErrorAction SilentlyContinue

Passo 'Destino que enche no meio da copia'
$tamanho = (Get-Item $imagem).Length
$pequeno = Join-Path $Trabalho 'pequeno.vhdx'
"create vdisk file=`"$pequeno`" maximum=$([int]($tamanho / 1MB) + 1500) type=expandable" | diskpart | Out-Null
$m = Montar $pequeno ReadWrite
Initialize-Disk $m -PartitionStyle GPT
New-Partition -DiskNumber $m -UseMaximumSize -DriveLetter T | Format-Volume -FileSystem NTFS -Force | Out-Null
$saida = Join-Path $Trabalho 'cheio.txt'
$p = Start-Process $Arca -ArgumentList 'backup', '--disco', $n, '--para', 'T:\', '--nome', 'cheio', '--sim' `
    -PassThru -WindowStyle Hidden -RedirectStandardOutput "$saida.1" -RedirectStandardError $saida
$null = $p.Handle # Sem isto, o PowerShell perde o codigo de saida.
$fim = (Get-Date).AddMinutes(2)
while (-not (Test-Path T:\cheio.vhdx.zst.parcial) -and (Get-Date) -lt $fim) { Start-Sleep -Milliseconds 20 }
fsutil file createnew T:\ocupa.bin ([IO.DriveInfo]::new('T').AvailableFreeSpace - 50MB) | Out-Host
$p.WaitForExit()
Get-Content $saida, "$saida.1" -Encoding utf8 | Out-Host
Exigir ($p.ExitCode -eq 1) 'codigo de saida 1'
Exigir ((Get-Content $saida -Raw) -match 'encheu') 'a mensagem diz que o disco encheu'
Exigir (((Get-ChildItem T:\ -File).Name -join ' ') -eq 'ocupa.bin') 'nada do Arca ficou no destino'
Exigir ((Sombras) -eq $antes) 'nenhuma foto sobrou'
Dismount-DiskImage $pequeno | Out-Null

Passo 'arca descompactar'
$abertas = Join-Path $Trabalho 'abertas'
New-Item -ItemType Directory $abertas | Out-Null
Rodar 0 @('descompactar', $imagem, '--para', $abertas) | Out-Null
$vhdx = Join-Path $abertas 'prova.vhdx'
Write-Host "comprimida: $([int]($tamanho / 1MB)) MB; VHDX: $([int]((Get-Item $vhdx).Length / 1MB)) MB"
$nomes = (Get-ChildItem $abertas).Name | Sort-Object
Exigir (($nomes -join ' ') -eq 'prova.ficha.txt prova.vhdx') 'so o VHDX e a ficha'
Exigir ($ficha -match (Get-FileHash $vhdx).Hash.ToLower()) 'o SHA-256 do VHDX tambem esta na ficha'
Exigir ((Get-FileHash $imagem).Hash.ToLower() -eq $hash) 'a imagem comprimida nao foi tocada'
Rodar 1 @('descompactar', $imagem, '--para', $abertas) | Out-Null

Passo 'O Windows abre o VHDX'
# A imagem tem os mesmos identificadores do disco de origem; os dois nao podem
# estar ligados ao mesmo tempo.
Dismount-DiskImage $origem | Out-Null
$n = Montar $vhdx ReadOnly
Get-Disk $n | Format-List FriendlyName, PartitionStyle, LogicalSectorSize, Size | Out-Host
$partes = @(Get-Partition -DiskNumber $n)
$partes | Format-Table PartitionNumber, Type, Size, Offset | Out-Host
Exigir ($partes.Count -eq 4) 'quatro particoes'
$partes | Where-Object Size -eq 5GB | Add-PartitionAccessPath -AccessPath 'S:\'
$encontrado = Resumos 'S:\'
Exigir ($encontrado.Count -eq $esperado.Count) "$($esperado.Count) arquivos na imagem"
$diferentes = @($esperado.Keys | Where-Object { $encontrado[$_] -ne $esperado[$_] })
Exigir ($diferentes.Count -eq 0) "todos iguais aos da origem $($diferentes | Select-Object -First 5)"
chkdsk S: | Out-Host
Exigir ($LASTEXITCODE -eq 0) 'chkdsk nao achou erro no volume principal'
$vol = ($partes | Where-Object Size -eq 300MB | Get-Volume).Path.TrimEnd('\')
chkdsk $vol | Out-Host
Exigir ($LASTEXITCODE -eq 0) 'chkdsk nao achou erro na recuperacao'
$fatImagem = $partes | Where-Object Size -eq 260MB | Get-Volume
Exigir ($fatImagem.FileSystemType -eq 'FAT32') 'a particao de inicializacao abre'
Dismount-DiskImage $vhdx | Out-Null

Passo 'arca conferir'
$s = Rodar 0 @('conferir', $vhdx)
Exigir ($s -match 'APROVADA') 'o VHDX continua aprovado depois de montado so para leitura'
$s = Rodar 0 @('conferir', $imagem)
Exigir ($s -match 'APROVADA') 'a imagem comprimida continua aprovada'
foreach ($a in $vhdx, $imagem) {
    $f = [IO.File]::Open($a, 'Open', 'ReadWrite')
    $f.Position = [long]($f.Length / 2); $b = $f.ReadByte()
    $f.Position = $f.Position - 1; $f.WriteByte($b -bxor 1); $f.Close()
    $s = Rodar 3 @('conferir', $a)
    Exigir ($s -match 'REPROVADA') "um byte alterado reprova: $(Split-Path $a -Leaf)"
}
Remove-Item $abertas -Recurse
New-Item -ItemType Directory $abertas | Out-Null
Rodar 3 @('descompactar', $imagem, '--para', $abertas) | Out-Null
Exigir (@(Get-ChildItem $abertas).Count -eq 0) 'imagem reprovada nao vira VHDX'

Write-Host "`nTUDO CERTO (setor de $Setor)" -ForegroundColor Green
