# Загрузка образов через Retriever

В примерах `mirror.example.com` — домен Retriever с доверенным сертификатом HTTPS. Замени его на свой домен. Логин `reader` и пароль зеркала относятся к Retriever. Используй отдельный пароль, который нигде больше не применяется. Примеры рассчитаны на чтение публичных образов из Docker Hub, Quay, GHCR и registry.k8s.io.

## Выбор источника

- Когда containerd использует Retriever как зеркало, он добавляет к запросу параметр `ns` с адресом исходного реестра. Тогда `quay.io/argoproj/argocd:v3.1.7` можно оставить в манифесте без изменений.
- При обращении к Retriever как к обычному registry укажи исходный реестр первым сегментом имени образа. Например, `mirror.example.com/quay.io/argoproj/argocd:v3.1.7`.
- Без `ns` и распознанного префикса Retriever обращается к Docker Hub. Для исключения неоднозначности лучше явно писать `mirror.example.com/docker.io/library/alpine:3.22`.

Не добавляй `/v2/` к имени хоста. Клиент сам формирует этот путь. Вход в реестр проверяет доступ к Retriever. Чтобы проверить скачивание, нужен отдельный pull.

## Docker Engine

```sh
docker login mirror.example.com --username reader
docker pull mirror.example.com/docker.io/library/alpine:3.22
docker pull mirror.example.com/quay.io/argoproj/argocd:v3.1.7
docker pull mirror.example.com/ghcr.io/stakater/reloader:v1.4.25
docker pull mirror.example.com/registry.k8s.io/pause:3.10
```

[Штатная настройка Docker Engine `registry-mirrors`](https://docs.docker.com/docker-hub/image-library/mirror/) применяется только к Docker Hub. При явном адресе клиент выбирает учётные данные именно для Retriever. Не рассчитывай, что `docker login mirror.example.com` авторизует прозрачный запрос к `docker.io`.

## Kubernetes с явным адресом

При явном имени образа с префиксом Retriever подойдёт обычный [imagePullSecret](https://kubernetes.io/docs/concepts/containers/images/#specifying-imagepullsecrets-on-a-pod) в namespace приложения. В нём должна быть запись для `mirror.example.com`. Пример части PodSpec при наличии секрета `retriever-login` типа `kubernetes.io/dockerconfigjson`:

```yaml
imagePullSecrets:
  - name: retriever-login
containers:
  - name: app
    image: mirror.example.com/docker.io/library/alpine:3.22
```

Этот способ не требует настройки зеркала на нодах. Если хочется оставить прежние имена образов, настраивай container runtime на каждой ноде, где могут запускаться поды, включая schedulable server-ноды.

## k3s

Объедини со своей конфигурацией `/etc/rancher/k3s/registries.yaml`. Впиши реальный пароль вместо `REPLACE_ME` на самой ноде, защити файл правами `0600`. Не коммить его с секретами.

```yaml
mirrors:
  docker.io:
    endpoint: ["https://mirror.example.com"]
  quay.io:
    endpoint: ["https://mirror.example.com"]
  ghcr.io:
    endpoint: ["https://mirror.example.com"]
  registry.k8s.io:
    endpoint: ["https://mirror.example.com"]
configs:
  "mirror.example.com":
    auth:
      username: reader
      password: "REPLACE_ME"
```

Примени изменения при плановом перезапуске `k3s` или `k3s-agent`. Особенности версий описаны в [документации k3s](https://docs.k3s.io/installation/private-registry). По умолчанию k3s может обратиться к оригинальному реестру после ошибки зеркала. Для ограничения такого поведения у явно перечисленных реестров в поддерживаемых версиях есть `--disable-default-registry-endpoint`.

Проверка на ноде:

```sh
sudo k3s crictl pull quay.io/argoproj/argocd:v3.1.7
```

## Обычный Kubernetes с containerd

Определи каталог `config_path` активного плагина CRI. Если параметр ещё не задан, примеры для `/etc/containerd/config.toml` приведены ниже. Сохрани имеющиеся настройки, секции TOML не дублируй.

Для containerd 2.x с конфигурацией версии 3:

```toml
[plugins."io.containerd.cri.v1.images".registry]
  config_path = "/etc/containerd/certs.d"
```

Для containerd 1.x с конфигурацией версии 2:

```toml
[plugins."io.containerd.grpc.v1.cri".registry]
  config_path = "/etc/containerd/certs.d"
```

После изменения основного конфига потребуется перезапуск containerd. Изменения в `hosts.toml` применяются без перезапуска. См. [настройку реестров containerd](https://github.com/containerd/containerd/blob/main/docs/hosts.md).

## k0s со встроенным containerd

В k0s 1.36 и новее со стандартным управляемым конфигом создай `/etc/k0s/containerd.d/cri-registry.toml`:

```toml
version = 3

[plugins."io.containerd.cri.v1.images".registry]
  config_path = "/etc/k0s/containerd.d/certs.d"
```

Если каталог уже настроен, используй его. Для более ранних версий сверь формат с [документацией k0s](https://docs.k0sproject.io/stable/runtime/#configuring-oci-registry-mirrors). При использовании внешнего CRI действуют правила выбранного runtime.

## Содержимое hosts.toml для containerd и k0s

Внутри `config_path` для каждого источника нужен свой файл вида `quay.io/hosts.toml`. Для Docker Hub имя каталога — `docker.io`, а адрес оригинала в `server` — `https://registry-1.docker.io`. Пример для Quay с разрешённым резервным обращением к оригиналу:

```toml
server = "https://quay.io"

[host."https://mirror.example.com"]
  capabilities = ["pull", "resolve"]

  [host."https://mirror.example.com".header]
    Authorization = "Basic REPLACE_WITH_BASE64"
```

Замени `REPLACE_WITH_BASE64` на Base64 от строки `reader:пароль` без завершающего перевода строки. Заголовок должен быть привязан только к секции хоста Retriever. Base64 легко декодируется, защити файл правами `0600`. Если на зеркале явно отключена авторизация, убери всю вложенную секцию `header`.

При `resolve` нода доверяет зеркалу выбор digest по тегу. Для предсказуемого развёртывания используй закреплённые digest. Если прямой доступ к оригиналу запрещён, не полагайся на порядок попыток. Для каждого реестра используй Retriever как единственный `server` с его параметрами на верхнем уровне согласно документации containerd или явно укажи хост Retriever в PodSpec.

## Podman и CRI-O

Для явного источника в Podman:

```sh
podman login --username reader mirror.example.com
podman pull mirror.example.com/quay.io/argoproj/argocd:v3.1.7
```

Для прозрачного зеркала [containers/image](https://github.com/containers/image/blob/main/docs/containers-registries.conf.5.md) использует `registries.conf`. Добавь нужные источники в существующую конфигурацию или создай `/etc/containers/registries.conf.d/50-retriever.conf`, если другие файлы не определяют те же префиксы. В отличие от containerd, здесь исходный адрес входит в путь:

```toml
[[registry]]
location = "quay.io"

[[registry.mirror]]
location = "mirror.example.com/quay.io"

[[registry]]
location = "docker.io"

[[registry.mirror]]
location = "mirror.example.com/docker.io"
```

По той же схеме добавляются `ghcr.io` и `registry.k8s.io`. Оригинал остаётся резервным источником. Чтобы исключить резервный источник, для него вместо секции с зеркалом используй прямое переназначение:

```toml
[[registry]]
prefix = "quay.io"
location = "mirror.example.com/quay.io"
```

[Podman](https://docs.podman.io/en/latest/markdown/podman-login.1.html) читает авторизацию пользователя, запускающего pull. Для постоянного хранения можно явно задать `--authfile` при входе и загрузке. CRI-O работает отдельно. Для прозрачной авторизации на ноде добавь запись для `mirror.example.com` в файл из параметра [`global_auth_file`](https://github.com/cri-o/cri-o/blob/main/docs/crio.conf.5.md) секции `[crio.image]`. Пример подготовки отдельного файла на машине с Podman при отсутствии ранее настроенных credentials:

```sh
sudo podman login --authfile /etc/crio/retriever-auth.json --username reader mirror.example.com
sudo chmod 600 /etc/crio/retriever-auth.json
```

```toml
[crio.image]
global_auth_file = "/etc/crio/retriever-auth.json"
```

## Проверка маршрута

В Kubernetes запускай проверку через `crictl pull` на ноде с настроенным CRI. Для `ctr` нужно отдельно передать `--hosts-dir`. Сверяй обращения к Retriever с логами runtime. Успешная загрузка сама по себе не доказывает, что запрос прошёл через зеркало, если разрешён резервный источник.
