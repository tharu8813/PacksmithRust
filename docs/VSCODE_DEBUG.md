# VS Code 디버깅 (Windows MSVC)

1. Rust stable MSVC, Visual Studio Build Tools 2022 (Desktop development with C++, Windows SDK), VS Code를 설치합니다. `rustup show`로 MSVC 도구 체인을 확인합니다.
2. Cargo.toml이 있는 저장소 루트 폴더를 VS Code로 엽니다. 확장 권장 목록에서 rust-analyzer와 C/C++ (Microsoft)를 설치합니다.
3. 실행 및 디버그에서 **Packsmith: Debug (Windows MSVC)** 를 선택하고 F5를 누릅니다. cargo build --locked로 Debug EXE 및 PDB를 빌드하고 디버거를 시작합니다.
4. src/main.rs 등의 실행 가능한 줄에 중단점을 지정하고 F10/F11로 이동합니다. Shift+F5로 종료합니다. 이미 실행 중인 Debug EXE에는 Attach 구성을 이용합니다.
5. Ctrl+Shift+B는 Debug 빌드, Tasks: Run Task에서 cargo: check / cargo: test를 실행할 수 있습니다. RUST_BACKTRACE=1을 설정합니다.

기본 Cargo host target 사용을 가정합니다. CARGO_BUILD_TARGET 또는 .cargo/config.toml에서 target을 지정하면 실제 EXE 경로에 맞춰 launch.json을 조정하세요. Debug 빌드는 기본 Cargo dev 프로필의 디버그 심볼을 사용합니다. Release EXE에는 동일한 심볼이 없을 수 있습니다. Microsoft C++ 디버거의 Rust 변수 표시 기능은 제한될 수 있습니다. F5 실제 실행, 중단점 및 Attach는 로컬 Windows VS Code에서 검증해야 합니다. 앱 내부 GLSL 검사 F5와 VS Code F5는 다른 기능입니다.
