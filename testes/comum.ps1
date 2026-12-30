# O que as provas usam. Quem chama define $Arca.

function Passo($t) { Write-Host "`n=== $t" -ForegroundColor Cyan }
function Exigir($condicao, $t) {
    if (-not $condicao) { throw "FALHOU: $t" }
    Write-Host "ok: $t"
}
# As respostas sao o que alguem digitaria, uma por linha.
function Rodar([int] $esperado, [string[]] $argumentos, [string[]] $respostas = @()) {
    Write-Host "> arca $($argumentos -join ' ')"
    # No PowerShell 5.1, com 'Stop', uma linha de erro do arca pararia o script.
    $ErrorActionPreference = 'Continue'
    $respostas | & $Arca @argumentos 2>&1 | ForEach-Object { "$_" } |
        Tee-Object -Variable saida | Out-Host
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
