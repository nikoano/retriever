# Локальная сборка Retriever для Android и Windows

[English](README.en.md) · [Русский](README.md) · [简体中文](README.zh-CN.md)

Команды выполняются из корня репозитория. Для сборки пакетов нужен Docker с BuildKit и Linux-контейнерами x86-64. Готовые файлы появляются в `dist` на машине, с которой запускается команда.

## Android

При сборке через Docker Gradle, Android SDK и NDK запускаются внутри контейнера. Устанавливать их на компьютере не требуется. GitHub Actions собирает APK на своём раннере. Для постоянной подписи при выпуске по тегу ключ хранится в секретах репозитория.

### Постоянный ключ

Для обновлений поверх установленного приложения нужен один и тот же ключ. Если APK уже выпускался с постоянной подписью, для следующих сборок используются исходное хранилище и пароли. При переходе с временной подписи на постоянную требуется [переустановка с потерей локальных профилей](../android/README.md#установка-и-обновление).

Для первого выпуска с постоянной подписью [генератор](new_keystore.py) создаёт ключ и случайный пароль. Нужны Python 3 и `keytool` из JDK в `JAVA_HOME` или `PATH`. В Windows с Python Launcher доступна команда `py packaging/new_keystore.py`.

```sh
python3 packaging/new_keystore.py
```

Появляются два файла, которые используются при каждой последующей сборке.

- `packaging/retriever.p12` — хранилище PKCS12 с закрытым ключом.
- `packaging/android.env` — имя ключа `ANDROID_KEY_ALIAS=retriever` и пароли `ANDROID_KEYSTORE_PASSWORD`, `ANDROID_KEY_PASSWORD`. Для этого хранилища оба пароля совпадают.

**Для обновлений нужна резервная копия обоих файлов в защищённом месте вне репозитория.** Оба файла исключены из Git. Если хотя бы один из них уже есть, генератор останавливается без перезаписи. При утрате одного файла нужна его исходная копия.

Эта пара подходит также для [сборки через Gradle](../android/README.md#сборка). Для обновлений между локальными сборками и выпусками на GitHub в [секретах GitHub Actions](../android/README.md#постоянный-ключ-для-github-actions) используется тот же ключ.

### Сборка APK

```sh
docker build -f packaging/retriever-android.dockerfile --output type=local,dest=dist/android .
```

[Dockerfile](retriever-android.dockerfile) создаёт один `dist/android/<версия>/retriever-android.apk` для ARM64 и x86-64. Версия берётся из корневого [Cargo.toml](../Cargo.toml).

Docker передаёт файлы подписи сборщику. При удалённой сборке нужен доверенный хост. Файлы подключаются только на [этапе подписи](sign-android.sh) и не попадают в экспорт. Неполная пара или неверный пароль прерывают сборку. Без обоих файлов сборка использует временный ключ.

Docker также поддерживает прежний формат `android.env` без отдельного `.p12`. Три параметра дополняются строкой `ANDROID_KEYSTORE_BASE64` с содержимым хранилища. Одновременное указание `retriever.p12` и `ANDROID_KEYSTORE_BASE64` прерывает сборку. Формат строк — `ИМЯ=значение` без кавычек. Файл содержит закрытый ключ и требует такой же защиты, как хранилище.

## Windows

```sh
docker build -f packaging/retriever-windows.dockerfile --output type=local,dest=dist/windows .
```

[Dockerfile](retriever-windows.dockerfile) создаёт два файла в `dist/windows/<версия>/`. Версия берётся из [desktop/Cargo.toml](../desktop/Cargo.toml).

- `retriever-desktop-windows-amd64-portable.exe` — переносной клиент.
- `retriever-desktop-windows-amd64.msi` — установщик для текущего пользователя.

Кросс-компиляция использует MinGW и компилятор шейдеров Windows SDK под Wine. Установщик собирается через wixl и msitools из [шаблона WiX](../desktop/packaging/windows.wxs). Четыре диалога Retriever сохраняются. Дополнительные диалоги WixUI_Common доступны только при сборке в Windows.
