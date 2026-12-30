[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [ValidateNotNullOrEmpty()]
    [string] $Archive
)

$ErrorActionPreference = 'Stop'

function Assert-That([bool] $Condition, [string] $Message) {
    if (-not $Condition) { throw $Message }
}

function Get-EncodedName([string] $Name) {
    return [Uri]::EscapeDataString($Name)
}

function Invoke-Http([string] $Method, [string] $Path, [byte[]] $Body = $null, [string] $HostHeader = $null, [string] $Origin = $null) {
    $request = [System.Net.Http.HttpRequestMessage]::new([System.Net.Http.HttpMethod]::new($Method), "$baseUrl$Path")
    try {
        if ($null -ne $Body) {
            $request.Content = [System.Net.Http.ByteArrayContent]::new($Body)
            $request.Content.Headers.ContentType = [System.Net.Http.Headers.MediaTypeHeaderValue]::new('application/octet-stream')
        }
        if ($HostHeader) { $request.Headers.Host = $HostHeader }
        if ($Origin) { [void] $request.Headers.TryAddWithoutValidation('Origin', $Origin) }
        $response = $client.SendAsync($request).GetAwaiter().GetResult()
        try {
            $bytes = $response.Content.ReadAsByteArrayAsync().GetAwaiter().GetResult()
            return [pscustomobject]@{
                Status = [int] $response.StatusCode
                Bytes = $bytes
                Text = [System.Text.Encoding]::UTF8.GetString($bytes)
            }
        }
        finally { $response.Dispose() }
    }
    finally { $request.Dispose() }
}

function Assert-Download([string] $Path, [byte[]] $Expected, [string] $Label) {
    $result = Invoke-Http 'GET' $Path
    Assert-That ($result.Status -eq 200) "$Label 下载状态码为 $($result.Status)"
    $sameBytes = [Convert]::ToBase64String($Expected) -ceq [Convert]::ToBase64String($result.Bytes)
    Assert-That $sameBytes "$Label 下载内容与上传内容不一致"
}

$archivePath = (Resolve-Path -LiteralPath $Archive).Path
$tempRoot = Join-Path ([IO.Path]::GetTempPath()) ("lan-file-share 测试 中文 " + [Guid]::NewGuid().ToString('N'))
$proc = $null
$client = $null
$handler = $null
$savedEnv = @{}
$envNames = @('HOST', 'PORT', 'ALLOW_REMOTE_ADMIN', 'LAN_FILE_SHARE_HOME', 'AGENT_ADMIN_KEY', 'AGENT_DOWNLOAD_KEY', 'PUBLIC_DIR')

try {
    foreach ($name in $envNames) {
        $item = Get-Item -LiteralPath "Env:$name" -ErrorAction SilentlyContinue
        $savedEnv[$name] = if ($null -ne $item) { [string] $item.Value } else { $null }
    }

    $zip = [System.IO.Compression.ZipFile]::OpenRead($archivePath)
    try {
        $roots = @($zip.Entries | ForEach-Object {
            $parts = $_.FullName.Replace('\', '/').Split('/', [System.StringSplitOptions]::RemoveEmptyEntries)
            if ($parts.Count -gt 0) { $parts[0] }
        } | Sort-Object -Unique)
        Assert-That ($roots.Count -eq 1) 'ZIP 必须只有一个顶层目录'
        $rootName = $roots[0]
        $requiredFiles = @('start.bat', 'lan-file-share.exe', 'README.txt', 'LICENSE.txt', 'firewall.bat')
        foreach ($required in $requiredFiles) {
            Assert-That (@($zip.Entries | Where-Object { $_.FullName.Replace('\', '/') -ceq "$rootName/$required" }).Count -eq 1) "ZIP 缺少或重复顶层文件 $required"
        }
        foreach ($entry in $zip.Entries) {
            $normalized = $entry.FullName.Replace('\', '/')
            Assert-That ($normalized.StartsWith("$rootName/", [StringComparison]::Ordinal)) 'ZIP 含有顶层目录以外的条目'
            if ($normalized -eq "$rootName/") { continue }
            Assert-That ($requiredFiles -ccontains $normalized.Substring($rootName.Length + 1)) "ZIP 含有未允许的条目：$normalized"
        }
    }
    finally { $zip.Dispose() }

    New-Item -ItemType Directory -Path $tempRoot | Out-Null
    Expand-Archive -LiteralPath $archivePath -DestinationPath $tempRoot
    $appDir = Join-Path $tempRoot $rootName
    Assert-That (Test-Path -LiteralPath (Join-Path $appDir 'start.bat') -PathType Leaf) '解压后找不到 start.bat'

    $listener = [System.Net.Sockets.TcpListener]::new([System.Net.IPAddress]::Loopback, 0)
    $listener.Start()
    $port = ([System.Net.IPEndPoint] $listener.LocalEndpoint).Port
    $listener.Stop()
    $baseUrl = "http://127.0.0.1:$port"
    $env:HOST = '127.0.0.1'
    $env:PORT = [string] $port
    foreach ($name in @('ALLOW_REMOTE_ADMIN', 'LAN_FILE_SHARE_HOME', 'AGENT_ADMIN_KEY', 'AGENT_DOWNLOAD_KEY', 'PUBLIC_DIR')) {
        Remove-Item -LiteralPath "Env:$name" -ErrorAction SilentlyContinue
    }

    $outLog = Join-Path $tempRoot 'launcher.stdout.log'
    $errLog = Join-Path $tempRoot 'launcher.stderr.log'
    $proc = Start-Process -FilePath $env:ComSpec -ArgumentList @('/d', '/c', 'start.bat') -WorkingDirectory $appDir -WindowStyle Hidden -RedirectStandardOutput $outLog -RedirectStandardError $errLog -PassThru

    $handler = [System.Net.Http.HttpClientHandler]::new()
    $handler.UseProxy = $false
    $handler.UseCookies = $false
    $client = [System.Net.Http.HttpClient]::new($handler)
    $client.Timeout = [TimeSpan]::FromSeconds(5)

    $ready = $false
    $deadline = [DateTime]::UtcNow.AddSeconds(60)
    while ([DateTime]::UtcNow -lt $deadline) {
        if ($proc.HasExited) { throw "start.bat 已退出，退出码 $($proc.ExitCode)" }
        try {
            $manage = Invoke-Http 'GET' '/manage'
            $agent = Invoke-Http 'GET' '/agent'
            if ($manage.Status -eq 200 -and $agent.Status -eq 200) { $ready = $true; break }
        }
        catch { Start-Sleep -Milliseconds 400; continue }
        Start-Sleep -Milliseconds 400
    }
    Assert-That $ready '等待 /manage 与 /agent 返回 200 超时'

    $keyResponse = Invoke-Http 'GET' '/api/local/admin-key'
    Assert-That ($keyResponse.Status -eq 200) "本机 admin-key 状态码为 $($keyResponse.Status)"
    $keyObject = $keyResponse.Text | ConvertFrom-Json
    Assert-That (-not [string]::IsNullOrWhiteSpace([string] $keyObject.key)) '本机 admin-key 响应未包含密钥'
    $keyObject = $null
    $keyResponse = $null

    $remoteHost = "remote.invalid:$port"
    $remoteOrigin = "http://remote.invalid:$port"
    foreach ($path in @('/api/local/admin-key', '/manage')) {
        $blocked = Invoke-Http 'GET' $path $null $remoteHost $remoteOrigin
        Assert-That ($blocked.Status -eq 403) "$path 的非本机 Host 应返回 403，实际为 $($blocked.Status)"
    }
    $remoteInboxList = Invoke-Http 'GET' '/api/inbox' $null $remoteHost $remoteOrigin
    Assert-That ($remoteInboxList.Status -eq 403) "非本机来源读取 /api/inbox 应返回 403，实际为 $($remoteInboxList.Status)"

    $sharedBytes = [System.Text.Encoding]::UTF8.GetBytes('共享测试内容：文件收发。')
    $inboxBytes = [System.Text.Encoding]::UTF8.GetBytes('收件箱测试内容：中文上传。')
    $sharedName = '中文 文件.txt'
    $inboxName = '收件 中文.txt'
    $upload = Invoke-Http 'PUT' ("/api/files?name=" + (Get-EncodedName $sharedName)) $sharedBytes
    Assert-That ($upload.Status -eq 201) "共享文件上传状态码为 $($upload.Status)"
    $savedShared = ($upload.Text | ConvertFrom-Json).name
    Assert-That ($savedShared -eq $sharedName) "共享文件保存名异常：$savedShared"
    Assert-Download ("/download/" + (Get-EncodedName $savedShared)) $sharedBytes '共享文件'

    $inboxUpload = Invoke-Http 'PUT' ("/api/inbox?name=" + (Get-EncodedName $inboxName)) $inboxBytes $remoteHost $remoteOrigin
    Assert-That ($inboxUpload.Status -eq 201) "非本机来源收件箱上传状态码为 $($inboxUpload.Status)"
    $savedInbox = ($inboxUpload.Text | ConvertFrom-Json).name
    Assert-That ($savedInbox -eq $inboxName) "收件箱文件保存名异常：$savedInbox"
    Assert-Download ("/received/" + (Get-EncodedName $savedInbox)) $inboxBytes '收件箱文件'

    $duplicateBytes = [System.Text.Encoding]::UTF8.GetBytes('重名上传的第二份内容。')
    $duplicate = Invoke-Http 'PUT' ("/api/files?name=" + (Get-EncodedName $sharedName)) $duplicateBytes
    Assert-That ($duplicate.Status -eq 201) "重名文件上传状态码为 $($duplicate.Status)"
    $duplicateName = ($duplicate.Text | ConvertFrom-Json).name
    Assert-That ($duplicateName -eq '中文 文件 (2).txt') "重名文件应使用递增名称，实际为 $duplicateName"
    Assert-Download ("/download/" + (Get-EncodedName $savedShared)) $sharedBytes '原共享文件（重名后）'
    Assert-Download ("/download/" + (Get-EncodedName $duplicateName)) $duplicateBytes '重名副本'

    $specialCases = @(
        @{ Input = 'CON.txt'; Expected = '_CON.txt' },
        @{ Input = '冒号:问号?.txt'; Expected = '冒号_问号_.txt' }
    )
    foreach ($case in $specialCases) {
        $bytes = [System.Text.Encoding]::UTF8.GetBytes("文件名测试 $($case.Input)")
        $specialUpload = Invoke-Http 'PUT' ("/api/files?name=" + (Get-EncodedName $case.Input)) $bytes
        Assert-That ($specialUpload.Status -eq 201) "$($case.Input) 上传状态码为 $($specialUpload.Status)"
        $actualName = ($specialUpload.Text | ConvertFrom-Json).name
        Assert-That ($actualName -eq $case.Expected) "$($case.Input) 应保存为 $($case.Expected)，实际为 $actualName"
        Assert-Download ("/download/" + (Get-EncodedName $actualName)) $bytes "$($case.Input)"
    }

    foreach ($relative in @('data/state.db', 'data/agent-admin.key', 'shared', 'inbox')) {
        Assert-That (Test-Path -LiteralPath (Join-Path $appDir $relative)) "隔离目录未生成预期数据路径：$relative"
    }
    Write-Output 'Windows portable smoke test passed: startup, Chinese path, local/remote permissions, file uploads/downloads, duplicate names, and Windows filename handling.'
}
finally {
    if ($null -ne $proc) {
        try {
            if (-not $proc.HasExited) {
                $proc.Kill($true)
                [void] $proc.WaitForExit(5000)
            }
        }
        catch { }
        $proc.Dispose()
    }
    if ($null -ne $client) { $client.Dispose() }
    if ($null -ne $handler) { $handler.Dispose() }
    foreach ($name in $envNames) {
        if ($null -eq $savedEnv[$name]) { Remove-Item -LiteralPath "Env:$name" -ErrorAction SilentlyContinue }
        else { Set-Item -LiteralPath "Env:$name" -Value $savedEnv[$name] }
    }
    if (Test-Path -LiteralPath $tempRoot) { Remove-Item -LiteralPath $tempRoot -Recurse -Force -ErrorAction SilentlyContinue }
}
