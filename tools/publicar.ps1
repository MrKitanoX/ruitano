# Publica uma versao nova no GitHub. O botao de atualizar do RUITANO encontra sozinho.
# Uso, na pasta do projeto:  .\tools\publicar.ps1 0.5.0 "O que mudou nesta versao"
param([Parameter(Mandatory)][string]$Versao, [Parameter(Mandatory)][string]$Notas)
$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot)
function Invoke-Step([string]$Nome, [scriptblock]$Passo) {
    Write-Host "== $Nome" -ForegroundColor Yellow
    & $Passo
    if ($LASTEXITCODE -ne 0) { throw "Parou em: $Nome. Nada mais foi enviado." }
}
if ($Versao -notmatch '^\d+\.\d+\.\d+$') { throw 'A versao precisa ser como 0.5.0.' }
$toml = @('Cargo.toml', 'installer\Cargo.toml') | ForEach-Object { Join-Path (Get-Location) $_ }
$atual = [regex]::Match([IO.File]::ReadAllText($toml[0]), '(?m)^version = "([\d.]+)"').Groups[1].Value
if ([version]$Versao -lt [version]$atual) { throw "A versao $Versao e menor que a atual, $atual." }
$ramo = git branch --show-current
if ($ramo -ne 'main') { throw "Voce esta no ramo '$ramo'. Junte as mudancas no main antes de publicar." }
Invoke-Step 'Conta do GitHub' { gh auth status }
Invoke-Step 'Versoes ja publicadas' { $script:tags = gh release list --limit 1000 --json tagName -q '.[].tagName' }
if ($tags -contains "v$Versao") { throw "A versao $Versao ja foi publicada." }
foreach ($f in $toml) { [IO.File]::WriteAllText($f, ([regex]'(?m)^version = "[\d.]+"').Replace([IO.File]::ReadAllText($f), "version = `"$Versao`"", 1)) }

Invoke-Step 'Testes' { cargo test --profile fast --lib }
Invoke-Step 'Programa' { cargo build --release }
Push-Location installer
try { Invoke-Step 'Testes do instalador' { cargo test }; Invoke-Step 'Instalador' { cargo build --release } } finally { Pop-Location }

# As duas ficam juntas para a assinatura cobrir exatamente o que sobe.
$sai = Join-Path (Get-Location) "target\publicar-$Versao"
New-Item -ItemType Directory -Force $sai | Out-Null
Copy-Item 'target\release\Ruitano.exe', 'installer\target\release\Ruitano-Setup.exe' $sai -Force
$chave = Join-Path $env:USERPROFILE 'Documents\RUITANO-chaves\principal.chave'
Invoke-Step 'Assinatura' { cargo run --release --example assinar -- assinar $chave $Versao $sai }

Invoke-Step 'Arquivos que mudaram' { git add -A; git status --short }
git diff --cached --quiet
if ($LASTEXITCODE -ne 0) { Invoke-Step 'Guardar' { git commit -q -m "RUITANO $Versao" } }
Invoke-Step 'Enviar o codigo' { git push -q origin main }
$ponto = git rev-parse HEAD
$arq = New-TemporaryFile
[IO.File]::WriteAllText($arq, $Notas)
Invoke-Step 'Publicar a versao' { gh release create "v$Versao" "$sai\Ruitano.exe" "$sai\Ruitano-Setup.exe" "$sai\Ruitano.assinatura" --target $ponto --title "RUITANO $Versao" --notes-file $arq }
Remove-Item $arq
Write-Host "Pronto: a versao $Versao esta no ar." -ForegroundColor Green
