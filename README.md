# Solera

Gestor de apps de GitHub para Windows, en Rust. Instala tu lista de apps y las mantiene al día, pero deja reposar cada versión antes de ponerla.

- **Al salir una versión:** aparece en la lista, sin avisar.
- **A los 3 días:** avisa.
- **A los 5 días:** instala la más nueva que ya los tenga, aunque haya otra más reciente.

Los plazos se cambian en Ajustes, y cada app puede ir sin espera o instalar solo cuando se pide.

## Apps incluidas

rustyfiles, Aeri (antes ytm-rs) y Zed. Rays Tuner va en «Personales», que no entra en «Instalar todo» ni en la lista que se comparte. Con «Añadir» se suma cualquier proyecto que publique un `.exe` o `.msi` de 64 bits en sus releases.

## Cómo protege

- Solo instala un archivo si su SHA-256 coincide con el que publica GitHub.
- Si el archivo de una versión cambia después de publicarse, o el repositorio pasa a otra cuenta, no lo instala.
- La espera cuenta desde la subida del archivo si es posterior a la publicación.
- Justo antes de instalar comprueba que la versión sigue publicada.
- Nunca cierra una app abierta: espera a que la cierres.
- Distingue la copia instalada de la portátil. Si no reconoce una copia, no la toca.

El SHA-256 detecta archivos alterados, no a un autor comprometido. Contra eso está la espera.

## Compilar

En Ubuntu 24.04, con `mingw-w64`: `./compilar.sh`. Deja `target/salida/solera.exe`.

`cargo test` pasa las pruebas. La opción `--features pruebas` permite usar otro servidor y otra fecha; el `.exe` que se reparte no la lleva.

Licencia MIT.
