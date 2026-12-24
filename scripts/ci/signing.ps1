# Signs a file with Azure Artifact Signing from the release workflow. See docs/CODE_SIGNING.md.
# Dot-source it:  . scripts/ci/signing.ps1

$ErrorActionPreference = 'Stop'

# The Azure Artifact Signing client, installed for this job only.
function Get-SignTool {
    $dir = Join-Path $env:RUNNER_TEMP 'sign-tool'
    $exe = Join-Path $dir 'sign.exe'
    if (-not (Test-Path $exe)) {
        dotnet tool install sign --tool-path $dir --version $env:SIGN_TOOL_VERSION | Out-Host
        if ($LASTEXITCODE -ne 0) { throw "couldn't install the signing client" }
    }
    return $exe
}

# Sign with the release job's existing GitHub OIDC identity. The pinned tool
# may not understand --azure-credential-type; supplying a fresh federated
# token makes WorkloadIdentityCredential available before ManagedIdentity.
function Invoke-Sign([string]$file) {
    if (-not $env:ACTIONS_ID_TOKEN_REQUEST_URL -or -not $env:ACTIONS_ID_TOKEN_REQUEST_TOKEN) {
        throw "No OIDC token available; the release job needs permissions: id-token: write"
    }
    if (-not $env:AZURE_CLIENT_ID -or -not $env:AZURE_TENANT_ID) {
        throw "The release job must supply the configured signing identity and tenant"
    }
    $uri = $env:ACTIONS_ID_TOKEN_REQUEST_URL + '&audience=api://AzureADTokenExchange'
    $token = (Invoke-RestMethod $uri -Headers @{ Authorization = "bearer $env:ACTIONS_ID_TOKEN_REQUEST_TOKEN" } -UseBasicParsing).value
    if ([string]::IsNullOrWhiteSpace($token)) { throw "GitHub did not return a signing identity token" }
    $tokenFile = Join-Path $env:RUNNER_TEMP ('azure-federated-token-' + [Guid]::NewGuid().ToString('N'))
    $previousTokenFile = $env:AZURE_FEDERATED_TOKEN_FILE
    try {
        [IO.File]::WriteAllText($tokenFile, $token)
        $env:AZURE_FEDERATED_TOKEN_FILE = $tokenFile
        $sign = Get-SignTool
        & $sign code trusted-signing $file `
            --trusted-signing-endpoint $env:SIGN_ENDPOINT `
            --trusted-signing-account $env:SIGN_ACCOUNT `
            --trusted-signing-certificate-profile $env:SIGN_PROFILE
        if ($LASTEXITCODE -ne 0) { throw "signing $file failed" }
    }
    finally {
        $env:AZURE_FEDERATED_TOKEN_FILE = $previousTokenFile
        Remove-Item -LiteralPath $tokenFile -ErrorAction SilentlyContinue
    }
}
