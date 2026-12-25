<#
원본 그림 한 장씩을 변형해 StockPet용 256x256 PNG 연속 이미지를 만든다.
사용법과 rig.json 형식은 같은 폴더의 SKILL.md에 있다. Windows PowerShell 전용.
#>
param(
  [Parameter(Mandatory)][string]$Source,   # 원본 PNG 폴더
  [Parameter(Mandatory)][string]$Out,      # 결과 폴더. 비어 있거나 없어야 한다
  [string]$Rig                             # rig.json 경로 (선택)
)
$ErrorActionPreference = 'Stop'
$Source = (Resolve-Path $Source).Path
$Out = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Out)
if ((Test-Path $Out) -and (Get-ChildItem $Out)) { throw "결과 폴더가 비어 있지 않습니다: $Out" }

Add-Type -ReferencedAssemblies System.Drawing -TypeDefinition @'
using System; using System.Collections.Generic; using System.Drawing; using System.Drawing.Imaging; using System.IO; using System.Runtime.InteropServices;
// 좌표 단위: 원본 높이를 390으로 본 값.
public class Src { public int W,H; public byte[] A; public double L,T,R,B;
 public Src(string f,int part){ using(var b=new Bitmap(f)){ int w=part==0?b.Width:b.Width/2; H=b.Height; W=w; var d=b.LockBits(new Rectangle(part==2?w:0,0,w,H),ImageLockMode.ReadOnly,PixelFormat.Format32bppArgb); A=new byte[w*H*4]; for(int y=0;y<H;y++) Marshal.Copy(new IntPtr(d.Scan0.ToInt64()+(long)y*d.Stride),A,y*w*4,w*4); b.UnlockBits(d); }
  int l=W,t=H,r=0,m=0; var rows=new int[H]; var cols=new int[W]; for(int y=0;y<H;y++)for(int x=0;x<W;x++) if(A[(y*W+x)*4+3]>=160){rows[y]++;cols[x]++;} for(int y=0;y<H;y++) if(rows[y]>=4){t=Math.Min(t,y);m=y+1;} for(int x=0;x<W;x++) if(cols[x]>=4){l=Math.Min(l,x);r=x+1;} double k=390.0/H; L=l*k;T=t*k;R=r*k;B=m*k; }
 public void Add(double x,double y,double[] o){ int i=(int)Math.Floor(x*H/390),j=(int)Math.Floor(y*H/390); if(i<0||j<0||i>=W||j>=H) return; int p=(j*W+i)*4; double a=A[p+3]; o[0]+=A[p]*a;o[1]+=A[p+1]*a;o[2]+=A[p+2]*a;o[3]+=a; } }
public class Pose { public double Sx=1,Sy=1,Shear,Rot,Dx,Dy,LiftL,LiftR,StepL,StepR,Cloud; public bool Blink; }
public class Clip { public Src S,Closed; public double Scale=1,PivotY=-1; public double[] Feet; public double[][] Eyes=new double[0][],Float=new double[0][],Still=new double[0][];
 public static bool In(double[][] r,double x,double y){ foreach(var q in r) if(x>q[0]&&y>q[1]&&x<q[2]&&y<q[3]) return true; return false; } }
public static class An {
 public static string Save(Clip c,Pose p,string dst){ var s=c.S; double k=c.Scale*256/390; k=Math.Min(k,252/(s.R-s.L)); double ox=c.Scale==1?0:128-(s.L+s.R)/2*k; ox=Math.Max(2-s.L*k,Math.Min(254-s.R*k,ox)); double oy=254-s.B*k; double cx=(s.L+s.R)/2, by=s.B, py=c.PivotY<0?by:c.PivotY; double cs=Math.Cos(-p.Rot),sn=Math.Sin(-p.Rot);
  var o=new byte[256*256*4]; const int N=4; bool edge=false; for(int Y=0;Y<256;Y++)for(int X=0;X<256;X++){ var q=new double[4]; for(int v=0;v<N;v++)for(int u=0;u<N;u++){ double x=(X+(u+.5)/N-ox)/k, y=(Y+(v+.5)/N-oy)/k;
    if(Clip.In(c.Still,x,y)){ s.Add(x,y,q); if(q[3]>0) continue; }
    if(Clip.In(c.Float,x,y-p.Cloud)){ s.Add(x,y-p.Cloud,q); if(q[3]>0) continue; }
    x-=p.Dx;y-=p.Dy; double rx=x-cx,ry=y-py; x=cx+rx*cs-ry*sn; y=py+rx*sn+ry*cs; y=by-(by-y)/p.Sy; x=cx+(x-cx-p.Shear*(by-y))/p.Sx;
    if(c.Feet!=null&&y>c.Feet[4]){ double f=c.Feet[4]; bool left=x<(c.Feet[1]+c.Feet[2])/2; double li=left?p.LiftL:p.LiftR, st=left?p.StepL:p.StepR; x-=st*Math.Min(1,(y-f)/12); y=f+(y-f)/(1-li); }
    if(Clip.In(c.Float,x,y)||Clip.In(c.Still,x,y)) continue;
    if(p.Blink&&c.Closed!=null&&Clip.In(c.Eyes,x,y)) c.Closed.Add(x,y,q); else s.Add(x,y,q); }
   int i=(Y*256+X)*4; double a=q[3]/(N*N); if(a>0){ for(int z=0;z<3;z++) o[i+z]=(byte)Math.Min(255,Math.Round(q[z]/q[3])); o[i+3]=(byte)Math.Round(a); if(a>100&&(X==0||Y==0||X==255||Y==255)) edge=true; } }
  Directory.CreateDirectory(Path.GetDirectoryName(dst)); using(var b=new Bitmap(256,256,PixelFormat.Format32bppArgb)){ var d=b.LockBits(new Rectangle(0,0,256,256),ImageLockMode.WriteOnly,PixelFormat.Format32bppArgb); Marshal.Copy(o,0,d.Scan0,o.Length); b.UnlockBits(d); b.Save(dst,ImageFormat.Png); } return edge?"잘림: "+dst:null; }
 static double S(double t){ return Math.Sin(2*Math.PI*t); } static double C(double t){ return Math.Cos(2*Math.PI*t); }
 static Pose Breath(double t,double a){ double b=(1-C(t))/2; return new Pose{Sy=1+a*b,Sx=1-a*.4*b}; }
 // 제자리 점프: 웅크림 → 뜀 → 착지
 static Pose Hop(double t,double h){ if(t<.2){ double q=Math.Sin(Math.PI*t/.2); return new Pose{Sy=1-.08*q,Sx=1+.05*q}; } if(t<.8){ double q=(t-.2)/.6; return new Pose{Dy=-h*4*q*(1-q),Sy=1+.04*Math.Abs(1-2*q),Sx=1-.02}; } { double q=Math.Sin(Math.PI*(t-.8)/.2); return new Pose{Sy=1-.06*q,Sx=1+.04*q}; } }
 // 뒤뚱뒤뚱 걷기: 한 발씩 들어 앞으로 옮긴다
 static Pose Step(double t,double lift,double stride,double sway,double bob){ double a=S(t); return new Pose{LiftL=Math.Max(0,a)*lift,LiftR=Math.Max(0,-a)*lift,StepL=-C(t)*stride,StepR=C(t)*stride,Shear=a*sway,Dy=-Math.Abs(a)*bob}; }
 static readonly double[] Q={.80,.88,1.04,.98,1};
 /// 동작 이름별 장수.
 public static readonly Dictionary<string,int> Counts=new Dictionary<string,int>{{"calm",24},{"healthy",16},{"joy",12},{"frenzy",8},{"gloomy",16},{"scream",6},{"patient",16},{"walk-a",8},{"walk-joy",8},{"walk-frenzy",8},{"walk-gloomy",8},{"walk-scream",8},{"sleep-happy",12},{"sleep-plain",12},{"sleep-nightmare",12},{"confused",12},{"drag",10},{"fall",6},{"land",5}};
 /// 동작의 i번째 프레임 자세. t = i / 장수. 움직임의 크기를 바꾸려면 여기를 고친다.
 public static Pose Motion(string name,double t,int i){ Pose p; switch(name){
   case "calm": p=Breath(t,.03); p.Blink=i==17; return p;
   case "healthy": p=Breath(t*2,.035); p.Shear=.03*S(t); p.Blink=i==11; return p;
   case "joy": return Hop(t,24);
   case "frenzy": p=new Pose{Dy=-9*Math.Abs(S(t)),Shear=.05*S(t),Sy=1-.05*Math.Abs(C(t)),Sx=1}; return p;
   case "gloomy": p=Breath(t,-.035); p.Shear=.012*S(t); p.Blink=i==9||i==10; return p;
   case "scream": return new Pose{Dx=(i%2==0?-3:3),Shear=.02*S(t),Sy=1+.015*C(t)};
   case "patient": p=Breath(t,.025); p.Shear=.03*S(t); return p;
   case "walk-a": return Step(t,.55,7,.035,3);
   case "walk-joy": return Step(t,.6,9,.05,9);
   case "walk-frenzy": return new Pose{Dy=-13*Math.Abs(S(t)),Shear=.07*S(t),Sy=1-.07*Math.Abs(C(t)),Sx=1};
   case "walk-gloomy": p=Step(t,.3,5,.025,1); p.Sy=.98; return p;
   case "walk-scream": return new Pose{Dx=(i%2==0?-2:2),Dy=-7*Math.Abs(S(t)),Shear=.05*S(t)};
   case "sleep-happy": p=Breath(t,.035); p.Cloud=4*S(t); return p;
   case "sleep-plain": return Breath(t,.035);
   case "sleep-nightmare": return new Pose{Rot=.035*S(t),Dx=i%2==0?-1.5:1.5,Cloud=3*S(t)};
   case "confused": return new Pose{Shear=.05*S(t),Sy=1-.015*Math.Abs(S(t)),Cloud=4*S(t*2)};
   case "drag": return new Pose{Rot=.12*S(t),Dy=-13};
   case "fall": return new Pose{Dy=-5,Rot=.07*S(t),Sy=1.03,Sx=.98,Dx=1.5*C(t*2)};
   case "land": return new Pose{Sy=Q[i],Sx=1+(1-Q[i])*.35};
  } throw new ArgumentException(name); } }
'@

$rigData = if ($Rig) { Get-Content $Rig -Raw -Encoding UTF8 | ConvertFrom-Json } else { [pscustomobject]@{} }
# 원본이 따로 없으면 비슷한 동작의 원본을 쓴다
$borrow = @{ 'healthy'='calm'; 'walk-a'='calm'; 'walk-joy'='joy'; 'walk-frenzy'='frenzy'; 'walk-gloomy'='gloomy'; 'walk-scream'='scream' }
$cache = @{}
function Get-Source($file, $part) {
  $key = "$file|$part"
  if (-not $cache[$key]) { $cache[$key] = New-Object Src (Join-Path $Source $file), $part }
  $cache[$key]
}
function Convert-Rects($list) { ,[double[][]]@($list | ForEach-Object { ,[double[]]$_ }) }

$total = 0; $skipped = @(); $clipped = 0
foreach ($name in [An]::Counts.Keys) {
  $base = $name
  $r = $rigData.$name
  if (-not $r -and $borrow[$name] -and -not (Test-Path (Join-Path $Source "$name.png"))) { $base = $borrow[$name]; $r = $rigData.$base }
  $file = if ($r.file) { $r.file } else { "$base.png" }
  if (-not (Test-Path (Join-Path $Source $file))) { $skipped += $name; continue }
  $clip = New-Object Clip
  $clip.S = Get-Source $file ([int]$r.part)
  if ($r.scale) { $clip.Scale = $r.scale }
  if ($r.pivotY) { $clip.PivotY = $r.pivotY }
  if ($r.feet) { $clip.Feet = [double[]]$r.feet }
  if ($r.float) { $clip.Float = Convert-Rects $r.float }
  if ($r.still) { $clip.Still = Convert-Rects $r.still }
  if ($r.eyes -and $r.closedEyes) { $clip.Eyes = Convert-Rects $r.eyes; $clip.Closed = Get-Source $r.closedEyes 0 }
  $n = [An]::Counts[$name]
  for ($i = 0; $i -lt $n; $i++) {
    $warning = [An]::Save($clip, [An]::Motion($name, $i / $n, $i), (Join-Path $Out "$name\$($i + 1).png"))
    if ($warning) { $clipped++; Write-Warning $warning }
  }
  $total += $n
  "{0,-16} {1,3}장" -f $name, $n
}
"합계 ${total}장, 잘린 프레임 ${clipped}장"
if ($skipped) { "원본이 없어 건너뜀: " + ($skipped -join ', ') }
