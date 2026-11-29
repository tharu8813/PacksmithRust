# Packsmith Studio · Rust Edition

Rust rewrite / source preview. 현재 버전은 `Cargo.toml`에서 관리합니다.

Minecraft Java Edition 리소스팩 편집기. 기존 Python 버전에서 코드를 옮기는 대신, 동작 명세를 참고해 Rust 네이티브 앱으로 새로 작성했습니다. Python, Node.js, WebView2를 실행 의존성으로 사용하지 않습니다. GUI는 egui/eframe 0.31.1 (OpenGL/Glow), 네트워크는 reqwest + rustls, 이미지 처리는 image, 데이터는 serde_json입니다.

## Windows 실행 / 빌드

1. https://rustup.rs/ 에서 Rust stable (MSVC) 설치. 이미 설치했다면 `rustup update stable`.
2. Visual Studio Build Tools 2022에서 **Desktop development with C++**, Windows SDK를 설치합니다.
3. 압축을 푼 폴더에서 `Start.bat` 실행. 첫 빌드는 crates.io 접근이 필요합니다.
4. `Build_EXE.bat`은 테스트 후 release 빌드하여 `dist/PacksmithStudio.exe`, 버전·아키텍처가 포함된 ZIP, SHA-256 체크섬을 생성합니다. ZIP에는 실행 파일, manifest.json, README.txt, Cargo.lock 및 선언 라이선스를 포함한 dependency-inventory.json, THIRD-PARTY-NOTICES.txt, third-party-index.json 및 third-party/ 라이선스 원문 후보가 포함되도록 작성했습니다. 같은 버전의 로컬 빌드는 이전 산출물을 교체합니다.

직접 실행:

```powershell
cargo check --all-targets --locked
cargo test --locked
cargo run --release --locked
```

현재 소스 미리보기입니다. Cargo.lock을 포함하며 Windows CI에서 PR #125까지 컴파일, 사용자 설정 테스트, Release 빌드, 실행 파일 버전 검증 및 ZIP 패키징을 확인했습니다. Windows GUI 실행, 실제 GPU 출력 및 Mojang 다운로드는 별도 검증이 필요합니다. CI 산출물은 Actions에서 확인할 수 있습니다. CI #492에서 성공한 잠금 파일을 복원하여 모든 CI 및 로컬 빌드 명령에 --locked를 다시 적용했습니다. 대상별 의존성 목록은 빌드/개발 의존성을 포함할 수 있습니다. PR #116에서 잠금 빌드 및 목록 패키징을 검증했습니다. 신규 라이선스 원문 수집은 패키지 내부 파일의 제한된 자동 탐색이며 누락·경고 항목을 기록합니다. 실제 고지 의무 및 내장 네이티브 코드의 전체 라이선스 검토는 별도 작업입니다. 고지 파일 패키징도 PR #117에서 통과했습니다. 서명된 설치 프로그램 또는 공개 릴리스는 아닙니다. [배포 개발 계획](docs/ROADMAP.md)을 참고하세요.

## 사용자 설정

창 크기·최대화, 카드/그룹 보기, 전체 에셋 다운로드 및 스냅샷 표시, 최근 프로젝트 최대 12개를 `%LOCALAPPDATA%/PacksmithStudioRust/settings.json`에 저장합니다. 최근 프로젝트는 직접 선택해 열며 자동으로 열지 않습니다. 목록 삭제는 실제 파일을 삭제하지 않습니다. 읽기 실패 또는 지원하지 않는 버전의 설정 파일은 덮어쓰지 않고 이번 실행 동안 저장을 비활성화합니다. 복구하려면 기존 파일을 백업하거나 이름을 변경하고 재시작하세요. 외부 컴파일러 실행 경로와 미저장 문서는 설정에 보관하지 않습니다. 여러 앱 인스턴스의 설정 병합은 지원하지 않습니다.

## 로컬 진단 및 오류 기록

상단 진단 / 오류 기록에서 현재 세션 보고서를 생성하거나 기존 보고서를 새로고침·열기·선택 삭제할 수 있습니다. `%LOCALAPPDATA%/PacksmithStudioRust/diagnostics/report-*.json`에는 앱 버전, OS 종류, 아키텍처, Unix 시간, 고정된 작업 종류 및 Rust 패닉의 코드 파일명/줄 정보만 기록합니다. 원본 오류 메시지, 패닉 메시지, 프로젝트 경로·내용, 설정 정보는 기록하지 않으며 자동 전송하지 않습니다. Rust 패닉, 네이티브 시작 오류 및 일반 오류가 있었던 정상 종료 세션에서 보고서 저장을 시도합니다. 최대 128개 이벤트, 보고서당 256 KiB, 디렉터리 내 24개 보고서 제한이며 한도에 도달하면 기존 파일을 삭제하지 않고 신규 저장을 중단합니다. 네이티브 크래시·강제 종료·OOM은 기록되지 않을 수 있고 여러 인스턴스의 동시 저장은 보장하지 않습니다. 공유 전 파일 내용을 확인하세요.

## Windows 설치 프로그램

x64 Windows용 미서명 설치 미리보기입니다. Inno Setup 6.3 이상을 설치한 개발 환경에서 `Build_EXE.bat` 실행 후 PowerShell로 `./scripts/build_installer.ps1`을 실행하면 `dist/PacksmithStudio-<version>-windows-x64-setup.exe` 및 SHA-256 체크섬을 생성합니다. 설치 원본은 기존 검증된 ZIP입니다. PR #120 CI에서 설치·동일 버전 재설치·제거 스모크 테스트 및 사용자 데이터 보존 검사를 통과했습니다. 기본 설치 위치는 `%LOCALAPPDATA%/Programs/Packsmith Studio`이며 관리자 권한을 요구하지 않습니다. 시작 메뉴 등록, 선택적 바탕화면 바로가기, Windows 앱 제거를 제공합니다. 기존 설치 경로 변경은 제거 후 다시 설치해야 합니다. 프로그램 실행 중에는 먼저 닫고 설치/제거하세요. 별도의 사용자 설정·캐시 폴더 및 프로젝트는 제거 대상으로 지정하지 않습니다. 설치 폴더는 프로젝트 보관에 사용하지 않는 것을 권장합니다. PR #122에서 검증한 설치 버전 정책은 등록 버전 및 기존 실행 파일의 버전을 비교하여 다운그레이드와 판별 불가능한 등록 버전을 거부합니다. 동일 버전 재설치는 허용합니다. PR #123 CI에서 동일 소스의 패치 버전을 올린 별도 실행 파일로 실제 설치·업그레이드·다운그레이드 차단·실행 파일 누락 복구를 검증했습니다. 테스트 버전은 배포하지 않습니다. 과거 릴리스와의 호환성, 서명, 정식 배포, 설치 중단 후 자동 롤백 및 데스크톱 UI 검증은 아직 남아 있습니다.

**설치 실패 대응:** 설치 프로그램은 앱을 자동으로 종료하지 않으며, 기존 실행 파일에 쓰기 접근이 불가능하면 설치를 중단합니다. 편집 내용을 먼저 저장하고 앱 및 파일을 잠근 프로그램을 닫은 뒤 다시 시도하세요. 실행 파일이 손상되거나 누락된 경우 신뢰할 수 있는 동일 버전 설치 파일로 재설치를 시도하세요. 등록 버전과 실행 파일 버전이 불일치하면 더 오래된 설치 파일을 강제로 사용하지 마세요. 사용자 프로젝트와 설정을 먼저 별도 백업하세요. 이 절차는 자동 롤백이나 모든 중단 상황의 복구를 보장하지 않습니다.

## 업데이트 확인 및 다운로드

상단 업데이트 메뉴에서 공식 GitHub 저장소의 최신 정식 릴리스를 직접 확인합니다. 현재 버전보다 높은 SemVer 정식 릴리스의 x64 설치 EXE 또는 ZIP과 같은 이름의 .sha256 파일이 함께 제공될 때 다운로드할 수 있습니다. 사용자 지정 폴더에 임시 다운로드 후 크기 및 SHA-256, 제공된 경우 GitHub 자산 digest를 검사한 뒤 기존 파일을 덮어쓰지 않고 저장합니다. 취소는 연결·읽기 타임아웃 범위 내에서 적용됩니다. 자동 실행, 설치 파일 교체, 프리릴리스 채널은 지원하지 않습니다. PR #122에서 검증한 자동 확인 옵션은 기본값이 꺼져 있으며, 활성화 시 실행당 한 번만 조회하고 새 버전을 상단 메뉴에 표시합니다. 자동 확인 중 옵션을 끄면 취소를 요청합니다. 오류 발생 시 수동 재시도가 가능합니다. 해시는 서명 및 게시자 인증을 대신하지 않습니다. 설치 전 저장 후 프로그램을 종료하고 서명 상태를 별도 확인하세요. 공개 릴리스 게시 및 실제 다운로드 종단 검증은 별도 작업입니다.

## 배포 검증 및 코드 서명 기반

`./scripts/verify_distribution.ps1`은 최종 EXE, ZIP, 설치 프로그램과 SHA-256 체크섬을 확인하고 `dist/release-verification.json`에 Windows Authenticode 상태 및 해시를 기록합니다. 기본 정책은 미서명 개발용 미리보기를 허용하지만 오류가 있는 서명은 거부합니다. `-RequireSigned -ExpectedThumbprint <인증서 지문>` 옵션은 Windows 검증 결과 Valid, 지정된 서명 인증서 지문, 타임스탬프 인증서 존재를 모두 요구합니다. 이 검사만으로 공개 배포를 승인하지 않습니다.

인증서를 보유한 개발자는 Windows SDK SignTool과 CurrentUser/My의 코드 서명 인증서, HTTPS RFC3161 타임스탬프 서버를 직접 지정해 `./scripts/sign_windows.ps1 -Executable <exe> -CertificateThumbprint <지문> -SignToolPath <signtool.exe> -TimestampUrl <주소>`를 실행할 수 있습니다. 원본을 변경하지 않고 검증된 .signed.exe 사본을 생성합니다. 서명된 앱을 `package_windows.ps1 -Executable <signed.exe>`로 패키징한 후 설치 프로그램을 빌드해야 합니다. 설치 프로그램 서명 후 체크섬을 다시 생성하고 최종 검증을 실행해야 합니다. 실제 인증서/개인키는 저장소나 CI에 등록하지 않았습니다. 서명된 제거 프로그램, 설치 내부 서명된 페이로드 확인, 라이선스 검토 및 공개 배포는 별도 작업입니다.

## 프로젝트 통합 테스트

`cargo test --locked project_integration::`으로 임시 폴더의 합성 리소스를 이용한 통합 테스트 3개를 실행합니다. 프로젝트 생성, JSON/GLSL 문서 수정·저장·재열기, 카탈로그, 모델 상속·참조·메시, PBR 동반 텍스처, 셰이더 include 분석, 애니메이션 PNG/메타데이터 저장·CPU 프레임 검사, ZIP 내보내기·가져오기 및 실패 시 기존 데이터 보존을 검사합니다. 실제 Minecraft 실행·다운로드, 네이티브 GUI 조작, 오디오 장치와 GPU 실출력 검증은 포함하지 않습니다.

## 네이티브 실행 검사 (CI 검증 대기)

CI #604에서 Windows 네이티브 실행이 종료 코드 1로 실패했으며 상세 시작 오류가 기록되지 않았습니다. Windows GUI 실행은 아직 검증되지 않았습니다. CI #614의 Linux GUI 실행 실패 원인은 X11 전용 libxkbcommon-x11.so 누락으로 확인되었으며, 런타임·개발 패키지 설치 및 빌드 전 동적 라이브러리 로드 검사를 추가했습니다(재검증 대기). 일반 CI는 Linux Xvfb 가상 디스플레이 및 Mesa 소프트웨어 OpenGL에서 실제 애플리케이션을 실행해 프레임버퍼 크기, 색상 다양성, 정상 종료를 검증합니다. Windows에서는 패키징 후 `./scripts/test_native_gui.ps1`을 OpenGL을 지원하는 데스크톱에서 실행하거나 별도 수동 Windows GUI 진단 워크플로를 실행하세요. 60초 제한과 실패/빈 화면 거부를 유지합니다. 성공 시 버전·프레임 수·크기·표본 색상 수·종료 여부만 기록합니다. 명시적 테스트 모드에서 실패 시 최대 4096문자의 오류 원문을 별도 .error.txt에 기록하며 일반 자동 진단에는 포함하지 않습니다. 실제 Windows GUI 실행, GPU 성능, 시각적 정확성, 편집 UI 상호작용, Minecraft 실행은 별도 검증이 필요합니다.

## VS Code 개발 및 디버깅

저장소 루트를 VS Code에서 열고 권장 확장 rust-analyzer 및 Microsoft C/C++를 설치합니다. 실행 및 디버그에서 **Packsmith: Debug (Windows MSVC)** 를 선택하고 F5를 누르면 Debug 빌드 후 디버거가 시작됩니다. Ctrl+Shift+B로 빌드, Tasks 메뉴에서 check/test를 실행할 수 있습니다. 자세한 설정은 [VS Code 디버깅 안내](docs/VSCODE_DEBUG.md)를 참고하세요.

## 작업 흐름

- 새 프로젝트 → 공식 버전 목록 → 정식 버전/스냅샷 검색 → 원본 리소스 준비 → 빈 폴더 지정 → 프로젝트 생성.
- 기본 클라이언트 JAR과 에셋 인덱스를 다운로드하고, 제공된 크기와 SHA-1을 확인합니다. 외부 에셋은 필요할 때 다운로드하거나 전체 다운로드를 선택할 수 있습니다. 캐시 경로: `%LOCALAPPDATA%/PacksmithStudioRust`.
- 블록 / 아이템 / GUI / 엔티티 / 셰이더 등 유형별 카탈로그에서 검색합니다. 썸네일, 목록, 필터, 페이지, 관련 리소스, 수정됨, 최근 작업을 제공합니다. 한국어 이름은 로컬에 해당 버전 ko_kr.json이 존재하는 경우 활용합니다.
- 파일을 열면 별도 탭에서 수정합니다. JSON은 원시 코드 대신 데이터 타입에 따른 속성 폼으로 편집합니다. 숫자, 문자열, bool, null, 배열, 객체, 속성 추가/삭제/이름 변경/타입 변경, 배열 이동, 참조 후보, 실행 취소를 지원하도록 작성했습니다. 모든 버전별 스키마 검증이나 전용 모델 UI가 구현된 것은 아닙니다.
- PNG 픽셀 편집: 연필, 지우개, 채우기, 스포이드, RGBA, 격자, 배율, 브러시, 회전, 반전, 리사이즈, 실행 취소/다시 실행. 4096px 크기 제한. 레이어 및 3D 렌더링은 후속 작업입니다.
- GLSL 편집: vsh/fsh/glsl/vert/frag, 구문 색상, 입력 중 및 Ctrl+Space 후보, 현재 코드와 로컬 import 식별자, 괄호/주석/main/import 기본 진단, 진단 위치 이동. 실제 의미론 검사는 [glslang](https://github.com/KhronosGroup/glslang/releases)의 glslangValidator.exe 또는 glslang.exe를 선택하고 F5를 누릅니다. 컴파일러는 동봉하지 않습니다. 현재 import 확장은 제한된 모델이며 실제 Minecraft 전처리와 완전히 동일하지 않습니다. 게임 내 렌더링 및 프로그램 링크 검증은 지원하지 않습니다.
- 사운드/기타 파일은 바이너리 내보내기 및 외부 파일 교체를 제공합니다. 재생 및 파형 편집은 아직 없습니다.
- Ctrl+S로 현재 탭 저장. 수정본을 원본 캐시와 분리합니다. ZIP 가져오기 및 내보내기는 프로젝트 작업본을 대상으로 하며 기본 원본 리소스는 내보내지 않습니다.

## 프로젝트 구조

```
.packsmith.json             프로젝트 이름/게임 버전
pack/pack.mcmeta            팩 메타데이터
pack/assets/...             사용자 수정/추가 파일
```

Python 버전의 위 구조는 읽을 수 있도록 설계했습니다. 다만 호환성을 테스트하지 않았으므로 기존 프로젝트를 복제한 뒤 여세요. Rust 캐시는 Python 캐시와 별도입니다. 오래된 버전은 리소스팩 구조가 없는 경우 지원하지 않으며, 팩 형식 자동 판별이 실패하면 직접 입력해야 합니다.

## 소스 구조

| 모듈 | 역할 |
|---|---|
| main.rs | GUI, 탭, 작업 스레드, 프로젝트 작업 |
| core.rs | Mojang 다운로드, 캐시, 프로젝트 저장, ZIP |
| catalog.rs | 리소스 종류, 검색용 이름과 분류 |
| forms.rs | 타입 보존 JSON 속성 폼 |
| pixel.rs | 이미지 캔버스와 픽셀 편집 |
| shader.rs | GLSL 구문 색상, 후보, 진단, 외부 컴파일러 연결 |

검증 상태 및 다음 작업: `docs/ROADMAP.md`.
