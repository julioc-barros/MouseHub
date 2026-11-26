# MouseHub

Painel independente (sem o software do fabricante) para configurar os mouses **Redragon M815** e **Attack Shark X11** no Windows, feito por engenharia reversa do protocolo USB/2.4G.

## Estrutura

| Pasta | O que é |
|---|---|
| `m815-rs/` | Código-fonte em Rust (biblioteca, CLI `m815`, interface gráfica `mousehub`). Leia o `README.md` e o `PROTOCOL.md` dentro dela. |
| `MouseHub/` | Binários prontos para uso (`MouseHub.exe`, `m815.exe`) e o `LEIA-ME.txt` com o passo a passo. |

## Para quem só quer usar
Abra `MouseHub/MouseHub.exe`. Use `MouseHub.exe --demo` para conhecer sem mouse conectado.

## Para compilar
```
cd m815-rs
cargo build --release
```
O diretório `target/` (vários GB) não vai para o Git.
