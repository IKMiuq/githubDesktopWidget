import { derived, writable } from 'svelte/store';

export type Locale = 'en' | 'ru';

const en = {
  'app.title': 'GitHub Desktop Widget',
  'app.status.loading': 'Starting backend…',
  'app.status.ready': 'Backend ready · v{version}',
  'app.status.error': 'Backend unavailable',
  'app.status.shuttingDown': 'Shutting down…',
  'nav.label': 'Main sections',
  'nav.activity': 'Activity',
  'nav.tasks': 'Tasks',
  'nav.profile': 'Profile',
  'common.noData': 'No data',
  'activity.empty.title': 'Connect GitHub to see your activity',
  'activity.empty.description':
    'GitHub Desktop Widget keeps your contribution activity, projects and profile in one lightweight desktop window. GitHub sign-in is not part of this skeleton build yet.',
  'activity.connect': 'Connect GitHub',
  'activity.connectPending': 'Connecting…',
  'activity.connectNotImplemented':
    'Connect GitHub is not available in this skeleton build. GitHub integration will be added in a later task.',
  'tasks.empty.title': 'No projects yet',
  'tasks.empty.description':
    'Projects, issues and pull requests will appear here after GitHub is connected.',
  'profile.empty.title': 'No profile data',
  'profile.empty.description':
    'Your GitHub profile and repositories will appear here after GitHub is connected.',
  'status.panel.label': 'Backend status',
  'errors.ipc': 'Backend request failed: {detail}',
  'errors.unknown': 'Unexpected error while talking to the backend.',
  'errors.statusLoad': 'Could not read backend status: {detail}',
  'footer.version': 'Skeleton · v{version}',
  'footer.cache': 'Offline cache · @{account} · {repos} repos · {issues} issues',
  'footer.cacheUnavailable': 'Offline cache unavailable',
} as const;

export type TranslationKey = keyof typeof en;

const ru: Record<TranslationKey, string> = {
  'app.title': 'GitHub Desktop Widget',
  'app.status.loading': 'Запуск backend…',
  'app.status.ready': 'Backend готов · v{version}',
  'app.status.error': 'Backend недоступен',
  'app.status.shuttingDown': 'Завершение работы…',
  'nav.label': 'Основные разделы',
  'nav.activity': 'Активность',
  'nav.tasks': 'Задачи',
  'nav.profile': 'Профиль',
  'common.noData': 'Нет данных',
  'activity.empty.title': 'Подключите GitHub, чтобы увидеть активность',
  'activity.empty.description':
    'GitHub Desktop Widget собирает активность, проекты и профиль в одном лёгком desktop-окне. Входа в GitHub в этом каркасном билде ещё нет.',
  'activity.connect': 'Connect GitHub',
  'activity.connectPending': 'Подключение…',
  'activity.connectNotImplemented':
    'Connect GitHub пока недоступен в этом каркасном билде. Интеграция с GitHub появится в отдельной задаче.',
  'tasks.empty.title': 'Проектов пока нет',
  'tasks.empty.description':
    'Проекты, issues и pull requests появятся здесь после подключения GitHub.',
  'profile.empty.title': 'Нет данных профиля',
  'profile.empty.description':
    'Профиль GitHub и репозитории появятся здесь после подключения GitHub.',
  'status.panel.label': 'Состояние backend',
  'errors.ipc': 'Ошибка запроса к backend: {detail}',
  'errors.unknown': 'Неожиданная ошибка при обращении к backend.',
  'errors.statusLoad': 'Не удалось получить состояние backend: {detail}',
  'footer.version': 'Каркас · v{version}',
  'footer.cache': 'Офлайн-кеш · @{account} · репозиториев: {repos} · задач: {issues}',
  'footer.cacheUnavailable': 'Офлайн-кеш недоступен',
};

export const messages: Record<Locale, Record<TranslationKey, string>> = {
  en: { ...en },
  ru,
};

export function translate(
  locale: Locale,
  key: TranslationKey,
  params: Record<string, string | number> = {},
): string {
  const template = messages[locale][key];
  return template.replace(/\{(\w+)\}/g, (match, name: string) =>
    name in params ? String(params[name]) : match,
  );
}

export const locale = writable<Locale>('en');

export function setLocale(next: Locale): void {
  locale.set(next);
}

export const t = derived(
  locale,
  ($locale) =>
    (key: TranslationKey, params?: Record<string, string | number>): string =>
      translate($locale, key, params),
);
