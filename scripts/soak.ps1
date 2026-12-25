# 실행 중인 StockPet의 메모리와 CPU를 주기적으로 기록한다 (설계서 12장 M5의 24시간 시험, Windows 전용).
#
#   powershell -ExecutionPolicy Bypass -File scripts/soak.ps1              # 24시간, 1분 간격
#   powershell -ExecutionPolicy Bypass -File scripts/soak.ps1 -Minutes 90 -Every 20
#
# 앱을 먼저 실행해 둔다. 끝나면 처음과 마지막 1/4 구간의 평균 메모리를 비교한다. 1/4 구간끼리
# 비교하므로 잠깐 오르내리는 값에는 흔들리지 않는다. AppMB는 웹뷰를 뺀 앱 자체의 메모리다.
param([double]$Minutes = 1440, [int]$Every = 60, [string]$Out = "$env:TEMP\stockpet-soak.csv")

$app = Get-Process stockpet -ErrorAction SilentlyContinue | Select-Object -First 1
if (-not $app) { Write-Error "StockPet을 먼저 실행하세요"; exit 1 }

# 앱과 웹뷰를 포함한 모든 자식 프로세스.
function Get-Family {
    $all = Get-CimInstance Win32_Process -Property ProcessId, ParentProcessId
    $ids = @([uint32]$app.Id)
    do {
        $count = $ids.Count
        $ids = @($all | Where-Object { $ids -contains $_.ProcessId -or $ids -contains $_.ParentProcessId } |
            ForEach-Object { $_.ProcessId })
    } while ($ids.Count -ne $count)
    Get-Process -Id $ids -ErrorAction SilentlyContinue
}

$rows = @()
$end = (Get-Date).AddMinutes($Minutes)
do {
    if ($app.HasExited) { Write-Error "StockPet이 종료됐습니다. 기록: $Out"; exit 1 }
    $family = Get-Family
    $rows += [pscustomobject]@{
        Time      = Get-Date -Format s
        Processes = @($family).Count
        PrivateMB = [math]::Round(($family | Measure-Object PrivateMemorySize64 -Sum).Sum / 1MB, 1)
        AppMB     = [math]::Round(($family | Where-Object Id -eq $app.Id).PrivateMemorySize64 / 1MB, 1)
        CpuSec    = [math]::Round(($family | Measure-Object CPU -Sum).Sum, 1)
        Handles   = ($family | Measure-Object HandleCount -Sum).Sum
    }
    $rows | Export-Csv $Out -NoTypeInformation -Encoding utf8
    Start-Sleep -Seconds $Every
} while ((Get-Date) -lt $end)

$part = [math]::Max(1, [math]::Floor($rows.Count / 4))
$first = ($rows | Select-Object -First $part | Measure-Object PrivateMB -Average).Average
$last = ($rows | Select-Object -Last $part | Measure-Object PrivateMB -Average).Average
"처음 {0:N1}MB, 마지막 {1:N1}MB, 차이 {2:N1}MB ({3}회 측정). 기록: {4}" -f $first, $last, ($last - $first), $rows.Count, $Out
