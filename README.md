# MouseHub — driver independente para Redragon M815 e Attack Shark X11 (Windows, engenharia reversa de protocolo USB/2.4G)

**MouseHub** é um painel de configuração independente, feito do zero por engenharia reversa, para dois mouses gamer que não têm suporte oficial decente no Windows fora do app do fabricante: o **Redragon M815** e o **Attack Shark X11**. Sem depender do software original (que em geral só existe em chinês/inglês, é pesado e não documenta nada), o MouseHub lê e grava DPI, taxa de polling, macros, atalhos, iluminação RGB, bateria e backup/restauração da flash do mouse, por cabo USB ou pelo dongle 2.4G. Se você chegou aqui procurando "Redragon M815 driver Linux", "Attack Shark X11 configurar sem software oficial" ou "engenharia reversa mouse USB 2.4G", é exatamente isso: o protocolo real desses mouses, documentado e reimplementado em Rust.

## Como o protocolo foi descoberto

Nenhum fabricante desses dois mouses publica a especificação do protocolo — só um app Windows fechado. A engenharia reversa seguiu dois caminhos, dependendo do mouse:

- **Redragon M815**: o app oficial ("Mouse Drive Beta") é uma aplicação .NET WinForms com um `HIDUsb.dll` nativo embutido (empacotado via Costura). Decompilando o código C# (`ilspycmd`) e desmontando a DLL nativa (build de debug, que ajudou bastante) foi possível extrair o formato exato dos pacotes HID de 17 bytes, os comandos, o mapa da flash de configuração (6912 bytes) e a lógica de macros/atalhos.
- **Attack Shark X11**: o app oficial (`AttackShark.exe`, um app genérico que atende várias dezenas de modelos da marca) foi instrumentado com **Frida**, capturando as chamadas `HidD_SetFeature`/`HidD_GetFeature` enquanto o app conversava com o mouse. A partir das chamadas capturadas, cada campo dos relatórios de feature (polling, DPI, cor do LED) foi isolado e confirmado de volta no hardware real.

Todo achado foi validado no hardware físico sempre que possível — não é só leitura de código, é checksum, byte a byte, confirmado por "escreve e lê de volta". O detalhamento completo, campo a campo, está em [`m815-rs/PROTOCOL.md`](m815-rs/PROTOCOL.md).

## Instalação e uso

### Só quero usar (não sou programador)
1. Baixe este repositório (botão **Code → Download ZIP**, ou `git clone`).
2. Abra a pasta `MouseHub/` e dê dois cliques em **`MouseHub.exe`**.
3. Conecte o mouse por **cabo USB** ou pelo **dongle 2.4G** (com o mouse ligado e acordado — mova-o um pouco).
4. A tela **Início** mostra os mouses conectados. Clique em um para configurá-lo, altere o que quiser e clique em **"Aplicar no mouse"** (ou `Ctrl+S`).
5. Quer só conhecer a interface sem ter o mouse em mãos? Abra com `MouseHub.exe --demo`.

O passo a passo completo (todas as telas, diagnóstico de Bluetooth, onde ficam os registros) está em [`MouseHub/LEIA-ME.txt`](MouseHub/LEIA-ME.txt).

### Linha de comando
O mesmo executável também funciona como CLI (`m815.exe`):
```
m815 devices                         # acha o mouse (cabo VID 3554:F55E, dongle 3554:F5D5)
m815 info                            # firmware, bateria, perfil, polling, DPI, LEDs, botões
m815 dpi set 2 1600                  # estágio 2 = 1600 DPI
m815 rate 1000                       # 125/250/500/1000/2000/4000 Hz
m815 backup original.bin             # salva toda a flash de configuração
```
Veja todos os comandos (macros, atalhos, LEDs, teste de polling, Bluetooth) em [`m815-rs/README.md`](m815-rs/README.md).

### Quero compilar do código-fonte
Requer [Rust](https://www.rust-lang.org/) (`rustup`):
```
cd m815-rs
cargo build --release
cargo test        # 55 testes: protocolo, flash, macros, DPI, diff, bateria, polling
```
Os binários saem em `m815-rs/target/release/` (`m815.exe`, `mousehub.exe`). Essa pasta `target/` não é versionada (pode passar de 1 GB).

## O que o painel faz hoje

- **Redragon M815** (cabo e dongle 2.4G): leitura e gravação de DPI (até 8 estágios, com cor por estágio), taxa de polling (125–4000 Hz, com conferência automática porque o firmware às vezes não aceita 2000/4000 Hz e volta para 1000 Hz sozinho), macros (até 70 ações), atalhos de teclado, remapeamento de botões, iluminação RGB (LED de DPI e barra de LED), teste real de taxa de polling, página de bateria com histórico de consumo, e backup/restauração completa da flash de configuração.
- **Attack Shark X11** (cabo e dongle 2.4G): detecção, taxa de polling, DPI do primeiro estágio (ainda experimental) e cor da luz.
- **Bluetooth** (ambos): leitura de bateria apenas — nenhum dos dois mouses expõe canal de configuração por BLE (confirmado em Windows, iOS e Android).
- Interface gráfica roda a comunicação com o mouse em outra thread (a janela nunca trava), com diff semântico (só avisa do que realmente vai mudar) e backup automático antes de cada gravação.
- `cargo test` roda 55 testes, inclusive contra um dump real de flash (`m815-rs/tests/fixtures/`), sem precisar do mouse físico conectado.

## Limitações conhecidas

- **Attack Shark X11**: macros, atalhos e remapeamento de botões ainda não foram implementados (só polling, DPI do estágio 1 e cor da luz).
- **Redragon M815**: macros, atalhos, iluminação e função dos botões foram validados apenas com o mouse simulado (`--demo`) — ainda não confirmados byte a byte no hardware real (DPI, taxa de polling, bateria e versão já foram).
- **Bluetooth**: por design do firmware, nenhum dos dois mouses permite configurar nada por BLE — só a bateria. A configuração feita por cabo/dongle vale também quando o mouse está em Bluetooth.
- **Sistema operacional**: o projeto foi desenvolvido e testado no Windows. O `Cargo.toml` já declara dependências condicionais para Linux (`wayland`/`x11` no `eframe`), mas o transporte HID específico (`CreateFileW`, Bluetooth via WinRT) ainda é código Windows-only — portar para Linux/macOS exigiria reescrever a camada de transporte.
- **Outros modelos**: só os dois mouses citados são suportados. Mouses "genéricos" do mesmo fabricante (Redragon, Attack Shark) com outro VID/PID não funcionam sem adaptar o protocolo.
- O RGB do próprio relatório `05` do Attack Shark X11 não altera o LED visível — função ainda não identificada (ver `PROTOCOL.md`).

## Roadmap / pontos de melhoria

- Validar no hardware real do Attack Shark X11: macros, atalhos e remapeamento de botões (hoje só a estrutura do M815 cobre isso).
- Decodificar o RGB "misterioso" do relatório `05` do X11 e a atualização de firmware (modo boot) do M815.
- Portar a camada de transporte para Linux/macOS (hidraw + BlueZ), já que a interface gráfica (egui) é multiplataforma.
- Suportar outros mouses da mesma família de protocolo (outros modelos Redragon com o mesmo `HIDUsb.dll`, por exemplo) — a arquitetura em `m815-rs/src/protocol.rs` e `flash.rs` já separa bem o que é genérico do que é específico de cada mouse.
- Empacotar instalador/MSI para facilitar a instalação de quem não quer lidar com `.exe` solto.

Contribuições, PRs e relatos de teste em outros mouses da mesma família são bem-vindos — abra uma *issue*.

## Estrutura do repositório

| Pasta | O que é |
|---|---|
| [`m815-rs/`](m815-rs/) | Código-fonte em Rust: biblioteca do protocolo, CLI (`m815`) e interface gráfica (`mousehub`). Leia [`m815-rs/README.md`](m815-rs/README.md) (uso completo) e [`m815-rs/PROTOCOL.md`](m815-rs/PROTOCOL.md) (protocolo, campo a campo). |
| [`MouseHub/`](MouseHub/) | Binários Windows prontos para uso (`MouseHub.exe`, `m815.exe`) e o passo a passo em [`LEIA-ME.txt`](MouseHub/LEIA-ME.txt). |

## Licença

[MIT](LICENSE) — uso livre, inclusive comercial, mantendo o aviso de direitos autorais.

## Sobre o autor

**Julio** · [github.com/julioc-barros](https://github.com/julioc-barros) · juliocbarros339@gmail.com

Desenvolvedor que gosta de abrir protocolos fechados: o MouseHub nasceu de não aceitar "o app oficial é isso que é" para dois mouses sem suporte decente fora do Windows. Também mantém outros projetos de engenharia reversa, como o [MotoBridge](https://github.com/julioc-barros/MotoBridge) e o [html2pdf-advpl-tlpp](https://github.com/julioc-barros/html2pdf-advpl-tlpp). Sugestões, dúvidas e relatos de uso em outros mouses são bem-vindos — abra uma *issue* ou escreva por e-mail.
