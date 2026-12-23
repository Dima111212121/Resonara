# Resonara

Нативный музыкальный плеер для Windows на Rust. Новая ветка основана на полном исходном коде [Spotifast 0.18.0](https://github.com/crmne/spotifast/tree/86b261220cee014a7f0c9f3dbdaa54145153e1e8) (MIT, © 2026 Carmine Paolino). Код находится в подмодуле `engine`. Сборка использует закреплённую ревизию и изменения из `native`. Предыдущий плеер перенесён в `classic`.

```powershell
git submodule update --init
python scripts/prepare.py
cd .work
cargo +1.98.0 build --locked --release --no-default-features --features soloist-native-audio --bin resonara
```
