//! Complete 10-locale translations for Vibex Bot Space UI and desktop Bot shell copy.
//!
//! Covers every locale shipped by Vibex (`En`, `ZhCn`, `ZhTw`, `Ja`, `Ko`,
//! `De`, `Fr`, `Es`, `PtBr`, `Ru`). `En`, `ZhCn`, and `ZhTw` are supplied
//! inline at call sites via [`BotSpaceLocale::tr`]; the remaining seven
//! locales resolve through this table first, falling back to the shared
//! `vibex_ui::locale_copy` catalog.

use crate::bridge::BotSpaceLocale;

struct TranslationRow {
    en: &'static str,
    ja: &'static str,
    ko: &'static str,
    de: &'static str,
    fr: &'static str,
    es: &'static str,
    pt_br: &'static str,
    ru: &'static str,
}

macro_rules! row {
    ($en:expr, $ja:expr, $ko:expr, $de:expr, $fr:expr, $es:expr, $pt:expr, $ru:expr $(,)?) => {
        TranslationRow {
            en: $en,
            ja: $ja,
            ko: $ko,
            de: $de,
            fr: $fr,
            es: $es,
            pt_br: $pt,
            ru: $ru,
        }
    };
}

const ROWS: &[TranslationRow] = &[
    row!(
        "#FF6B9D or rgb(255, 107, 157)",
        "#FF6B9D または rgb(255, 107, 157)",
        "#FF6B9D 또는 rgb(255, 107, 157)",
        "#FF6B9D oder rgb(255, 107, 157)",
        "#FF6B9D ou rgb(255, 107, 157)",
        "#FF6B9D o rgb(255, 107, 157)",
        "#FF6B9D ou rgb(255, 107, 157)",
        "#FF6B9D или rgb(255, 107, 157)"
    ),
    row!(
        "3D Silhouette",
        "3D シルエット",
        "3D 실루엣",
        "3D-Silhouette",
        "Silhouette 3D",
        "Silueta 3D",
        "Silhueta 3D",
        "3D-силуэт"
    ),
    row!(
        "Active",
        "アクティブ",
        "활성",
        "Aktiv",
        "Actif",
        "Activo",
        "Ativo",
        "Активен"
    ),
    row!(
        "Active Reply Target",
        "現在の返信対象",
        "현재 응답 대상",
        "Aktives Antwortziel",
        "Cible de réponse active",
        "Destino de respuesta activo",
        "Alvo de resposta ativo",
        "Активная цель ответа"
    ),
    row!(
        "Active Workers",
        "稼働中のワーカー",
        "활성 워커",
        "Aktive Worker",
        "Workers actifs",
        "Workers activos",
        "Workers ativos",
        "Активные воркеры"
    ),
    row!(
        "Add",
        "追加",
        "추가",
        "Hinzufügen",
        "Ajouter",
        "Añadir",
        "Adicionar",
        "Добавить"
    ),
    row!(
        "Add Bot",
        "Bot を追加",
        "Bot 추가",
        "Bot hinzufügen",
        "Ajouter un Bot",
        "Añadir Bot",
        "Adicionar Bot",
        "Добавить Bot"
    ),
    row!(
        "Adopt your first Bot",
        "最初の Bot を迎える",
        "첫 번째 Bot 입양하기",
        "Adoptiere deinen ersten Bot",
        "Adoptez votre premier Bot",
        "Adopta tu primer Bot",
        "Adote seu primeiro Bot",
        "Заведите своего первого Bot"
    ),
    row!(
        "Agent",
        "エージェント",
        "에이전트",
        "Agent",
        "Agent",
        "Agente",
        "Agente",
        "Агент"
    ),
    row!(
        "Agent & Model",
        "エージェントとモデル",
        "에이전트 및 모델",
        "Agent & Modell",
        "Agent et modèle",
        "Agente y modelo",
        "Agente e modelo",
        "Агент и модель"
    ),
    row!(
        "Agent account",
        "エージェントアカウント",
        "에이전트 계정",
        "Agent-Konto",
        "Compte Agent",
        "Cuenta de agente",
        "Conta de agente",
        "Аккаунт агента"
    ),
    row!(
        "Agent default",
        "エージェント既定",
        "에이전트 기본값",
        "Agent-Standard",
        "Défaut de l'agent",
        "Predeterminado del agente",
        "Padrão do agente",
        "По умолчанию агента"
    ),
    row!(
        "Agent, Provider & Runtime Options",
        "エージェント・プロバイダー・実行オプション",
        "에이전트, 프로바이더 및 런타임 옵션",
        "Agent, Anbieter & Laufzeitoptionen",
        "Agent, fournisseur et options d'exécution",
        "Agente, proveedor y opciones de ejecución",
        "Agente, provedor e opções de execução",
        "Агент, провайдер и параметры запуска"
    ),
    row!(
        "All",
        "すべて",
        "전체",
        "Alle",
        "Tous",
        "Todos",
        "Todos",
        "Все"
    ),
    row!(
        "All Bots are already in this group.",
        "すべての Bot がすでにこのグループに参加しています。",
        "모든 Bot이 이미 이 그룹에 참여하고 있습니다.",
        "Alle Bots sind bereits in dieser Gruppe.",
        "Tous les Bots sont déjà dans ce groupe.",
        "Todos los Bots ya están en este grupo.",
        "Todos os Bots já estão neste grupo.",
        "Все Bot уже состоят в этой группе."
    ),
    row!(
        "Amber",
        "アンバー",
        "앰버",
        "Bernstein",
        "Ambre",
        "Ámbar",
        "Âmbar",
        "Янтарь"
    ),
    row!(
        "Apply",
        "適用",
        "적용",
        "Anwenden",
        "Appliquer",
        "Aplicar",
        "Aplicar",
        "Применить"
    ),
    row!(
        "Apply disk",
        "ディスク内容を適用",
        "디스크 버전 적용",
        "Disk-Version übernehmen",
        "Appliquer le disque",
        "Aplicar disco",
        "Aplicar do disco",
        "Применить с диска"
    ),
    row!(
        "Archive Selected",
        "選択項目をアーカイブ",
        "선택 항목 보관",
        "Auswahl archivieren",
        "Archiver la sélection",
        "Archivar selección",
        "Arquivar selecionados",
        "Архивировать выбранные"
    ),
    row!(
        "Ask this Bot to spin up a teammate",
        "この Bot に協力する仲間を作成してもらう",
        "이 Bot에게 협업할 새 Bot 생성 요청하기",
        "Diesen Bot bitten, einen Teamkollegen zu erstellen",
        "Demander à ce Bot de créer un coéquipier",
        "Pide a este Bot que cree un compañero",
        "Peça a este Bot para criar um colega",
        "Попросите этого Bot создать помощника"
    ),
    row!(
        "Authorized Projects",
        "許可されたプロジェクト",
        "권한이 부여된 프로젝트",
        "Autorisierte Projekte",
        "Projets autorisés",
        "Proyectos autorizados",
        "Projetos autorizados",
        "Разрешённые проекты"
    ),
    row!(
        "Auto (Lead)",
        "自動（リード）",
        "자동 (리드)",
        "Auto (Leitung)",
        "Auto (Principal)",
        "Auto (Líder)",
        "Auto (Líder)",
        "Авто (Ведущий)"
    ),
    row!(
        "Auto (default)",
        "自動（既定）",
        "자동 (기본값)",
        "Auto (Standard)",
        "Auto (par défaut)",
        "Auto (predeterminado)",
        "Auto (padrão)",
        "Авто (по умолчанию)"
    ),
    row!(
        "Autonomy",
        "自律性",
        "자율성",
        "Autonomie",
        "Autonomie",
        "Autonomía",
        "Autonomia",
        "Автономность"
    ),
    row!(
        "Bear",
        "クマ",
        "곰",
        "Bär",
        "Ours",
        "Oso",
        "Urso",
        "Медведь"
    ),
    row!(
        "Begin a clean thread while keeping memory",
        "記憶を保ったまま新しい会話を開始",
        "기억을 유지한 채 새 대화 시작",
        "Neuen Thread starten und Erinnerungen behalten",
        "Démarrer un nouveau fil en gardant la mémoire",
        "Iniciar un nuevo hilo manteniendo la memoria",
        "Iniciar uma nova conversa mantendo a memória",
        "Начать новый диалог, сохранив память"
    ),
    row!(
        "Bot Group",
        "Bot グループ",
        "Bot 그룹",
        "Bot-Gruppe",
        "Groupe de Bots",
        "Grupo de Bots",
        "Grupo de Bots",
        "Группа Bot"
    ),
    row!(
        "Bot name",
        "Bot 名",
        "Bot 이름",
        "Bot-Name",
        "Nom du Bot",
        "Nombre del Bot",
        "Nome do Bot",
        "Имя Bot"
    ),
    row!(
        "Bot name cannot be empty.",
        "Bot 名を入力してください。",
        "Bot 이름은 비워 둘 수 없습니다.",
        "Der Bot-Name darf nicht leer sein.",
        "Le nom du Bot ne peut pas être vide.",
        "El nombre del Bot no puede estar vacío.",
        "O nome do Bot não pode ficar vazio.",
        "Имя Bot не может быть пустым."
    ),
    row!(
        "Bots", "Bots", "Bots", "Bots", "Bots", "Bots", "Bots", "Боты"
    ),
    row!(
        "Browse home files & project permissions",
        "ホームファイルとプロジェクト権限を確認",
        "홈 파일 및 프로젝트 권한 탐색",
        "Home-Dateien & Projektberechtigungen durchsuchen",
        "Parcourir les fichiers et permissions de projet",
        "Explorar archivos locales y permisos de proyectos",
        "Explorar arquivos locais e permissões de projetos",
        "Просмотр файлов и прав проектов"
    ),
    row!(
        "Bullet Points",
        "箇条書き",
        "글머리 기호",
        "Stichpunkte",
        "Points clés",
        "Viñetas",
        "Tópicos",
        "Списком"
    ),
    row!(
        "Cancel",
        "キャンセル",
        "취소",
        "Abbrechen",
        "Annuler",
        "Cancelar",
        "Cancelar",
        "Отмена"
    ),
    row!(
        "Cat",
        "ネコ",
        "고양이",
        "Katze",
        "Chat",
        "Gato",
        "Gato",
        "Кот"
    ),
    row!(
        "Cautious",
        "慎重",
        "신중함",
        "Vorsichtig",
        "Prudent",
        "Cauteloso",
        "Cauteloso",
        "Осторожный"
    ),
    row!(
        "Click any Bot above to bring it to center and make it yours, or jump straight into a classic shape.",
        "上の Bot をクリックして中央に選び自分用にカスタマイズするか、定番スタイルから始めましょう。",
        "위의 Bot을 클릭해 중앙으로 가져와 나만의 Bot으로 만들거나, 기본 형태로 바로 시작하세요.",
        "Klicke oben auf einen Bot, um ihn auszuwählen und anzupassen, oder starte direkt mit einer klassischen Form.",
        "Cliquez sur un Bot ci-dessus pour le sélectionner et le personnaliser, ou commencez avec une forme classique.",
        "Haz clic en cualquier Bot de arriba para personalizarlo, o empieza directamente con una forma clásica.",
        "Clique em qualquer Bot acima para personalizá-lo ou comece direto com um formato clássico.",
        "Нажмите на любого Bot выше, чтобы выбрать и настроить его, или начните с классического образа."
    ),
    row!(
        "Close",
        "閉じる",
        "닫기",
        "Schließen",
        "Fermer",
        "Cerrar",
        "Fechar",
        "Закрыть"
    ),
    row!(
        "Code Worker · Off",
        "コードワーカー · オフ",
        "코드 워커 · 끔",
        "Code-Worker · Aus",
        "Worker code · Désactivé",
        "Worker de código · Desactivado",
        "Worker de código · Desligado",
        "Воркер кода · Выкл"
    ),
    row!(
        "Code Worker · On",
        "コードワーカー · オン",
        "코드 워커 · 켬",
        "Code-Worker · Ein",
        "Worker code · Activé",
        "Worker de código · Activado",
        "Worker de código · Ligado",
        "Воркер кода · Вкл"
    ),
    row!(
        "Code workers",
        "コードワーカー",
        "코드 워커",
        "Code-Worker",
        "Workers de code",
        "Workers de código",
        "Workers de código",
        "Воркеры кода"
    ),
    row!(
        "Computer",
        "コンピューター",
        "컴퓨터",
        "Computer",
        "Ordinateur",
        "Equipo",
        "Computador",
        "Компьютер"
    ),
    row!(
        "Computer & workspace",
        "コンピューターとワークスペース",
        "컴퓨터 및 워크스페이스",
        "Computer & Arbeitsbereich",
        "Ordinateur et espace de travail",
        "Equipo y espacio de trabajo",
        "Computador e espaço de trabalho",
        "Компьютер и рабочая область"
    ),
    row!(
        "Concise",
        "簡潔",
        "간결함",
        "Knapp",
        "Concis",
        "Conciso",
        "Conciso",
        "Кратко"
    ),
    row!(
        "Configure",
        "設定",
        "설정",
        "Konfigurieren",
        "Configurer",
        "Configurar",
        "Configurar",
        "Настроить"
    ),
    row!(
        "Configure provider in Settings",
        "設定でプロバイダーを構成してください",
        "설정에서 프로바이더를 구성하세요",
        "Anbieter in den Einstellungen konfigurieren",
        "Configurer le fournisseur dans les paramètres",
        "Configura el proveedor en Ajustes",
        "Configure o provedor em Configurações",
        "Настройте провайдера в Настройках"
    ),
    row!(
        "Confirm delete",
        "削除を確認",
        "삭제 확인",
        "Löschen bestätigen",
        "Confirmer la suppression",
        "Confirmar eliminación",
        "Confirmar exclusão",
        "Подтвердить удаление"
    ),
    row!(
        "Controls when the Bot asks before running tools or routines.",
        "ツールやルーチンを実行する前に Bot が確認するタイミングを制御します。",
        "도구나 루틴을 실행하기 전에 Bot이 확인을 요청하는 기준을 제어합니다.",
        "Steuert, wann der Bot vor dem Ausführen von Tools oder Routinen nachfragt.",
        "Contrôle quand le Bot demande confirmation avant d'exécuter des outils ou routines.",
        "Controla cuándo el Bot pregunta antes de ejecutar herramientas o rutinas.",
        "Controla quando o Bot pergunta antes de executar ferramentas ou rotinas.",
        "Определяет, когда Bot запрашивает подтверждение перед запуском инструментов или задач."
    ),
    row!(
        "Copied.",
        "コピーしました。",
        "복사되었습니다.",
        "Kopiert.",
        "Copié.",
        "Copiado.",
        "Copiado.",
        "Скопировано."
    ),
    row!(
        "Copy",
        "コピー",
        "복사",
        "Kopieren",
        "Copier",
        "Copiar",
        "Copiar",
        "Копировать"
    ),
    row!(
        "Coral",
        "コーラル",
        "코랄",
        "Koralle",
        "Corail",
        "Coral",
        "Coral",
        "Коралловый"
    ),
    row!(
        "Create Group",
        "グループを作成",
        "그룹 만들기",
        "Gruppe erstellen",
        "Créer un groupe",
        "Crear grupo",
        "Criar grupo",
        "Создать группу"
    ),
    row!(
        "Create a routine: every morning at 9:00, ",
        "ルーチンを作成：毎朝 9:00 に、",
        "루틴 생성: 매일 오전 9:00에 ",
        "Routine erstellen: jeden Morgen um 9:00 Uhr, ",
        "Créer une routine : chaque matin à 9h00, ",
        "Crear una rutina: cada mañana a las 9:00, ",
        "Criar uma rotina: todas as manhãs às 9:00, ",
        "Создать задачу: каждое утро в 9:00, "
    ),
    row!(
        "Create a specialist Bot responsible for ",
        "次の領域を担当する専門 Bot を作成して：",
        "다음 업무를 담당할 전문 Bot을 만들어 줘: ",
        "Erstelle einen Spezialisten-Bot zuständig für ",
        "Créer un Bot spécialiste chargé de ",
        "Crear un Bot especialista encargado de ",
        "Criar um Bot especialista responsável por ",
        "Создай специализированного Bot, отвечающего за "
    ),
    row!(
        "Create a specialist research Bot to collaborate with you",
        "あなたと協力するリサーチ専門 Bot を作成して",
        "함께 협업할 리서치 전문 Bot을 만들어 줘",
        "Erstelle einen spezialisierten Recherche-Bot für die Zusammenarbeit",
        "Crée un Bot de recherche spécialisé pour collaborer avec toi",
        "Crea un Bot de investigación especializado para colaborar contigo",
        "Crie um Bot especialista em pesquisa para colaborar com você",
        "Создай специализированного Bot-исследователя для совместной работы"
    ),
    row!(
        "Create routine",
        "ルーチンを作成",
        "루틴 만들기",
        "Routine erstellen",
        "Créer la routine",
        "Crear rutina",
        "Criar rotina",
        "Создать задачу"
    ),
    row!(
        "Create your first Bot",
        "最初の Bot を作成",
        "첫 번째 Bot 만들기",
        "Ersten Bot erstellen",
        "Créer votre premier Bot",
        "Crea tu primer Bot",
        "Crie seu primeiro Bot",
        "Создайте первого Bot"
    ),
    row!(
        "Cross-Session DREAM",
        "セッション横断 DREAM",
        "크로스 세션 DREAM",
        "Sitzungsübergreifendes DREAM",
        "DREAM inter-sessions",
        "DREAM entre sesiones",
        "DREAM entre sessões",
        "Межсессионный DREAM"
    ),
    row!(
        "Custom",
        "カスタム",
        "사용자 지정",
        "Benutzerdefiniert",
        "Personnalisé",
        "Personalizado",
        "Personalizado",
        "Свой"
    ),
    row!(
        "Custom Silhouette",
        "カスタムシルエット",
        "사용자 지정 실루엣",
        "Eigene Silhouette",
        "Silhouette personnalisée",
        "Silueta personalizada",
        "Silhueta personalizada",
        "Свой силуэт"
    ),
    row!(
        "Custom image",
        "カスタム画像",
        "사용자 지정 이미지",
        "Eigenes Bild",
        "Image personnalisée",
        "Imagen personalizada",
        "Imagem personalizada",
        "Своё изображение"
    ),
    row!(
        "Customize",
        "カスタマイズ",
        "사용자 지정",
        "Anpassen",
        "Personnaliser",
        "Personalizar",
        "Personalizar",
        "Настроить"
    ),
    row!(
        "Daily 09:00",
        "毎日 09:00",
        "매일 09:00",
        "Täglich 09:00",
        "Quotidien 09:00",
        "Diario 09:00",
        "Diário 09:00",
        "Ежедневно 09:00"
    ),
    row!(
        "Daily 18:00",
        "毎日 18:00",
        "매일 18:00",
        "Täglich 18:00",
        "Quotidien 18:00",
        "Diario 18:00",
        "Diário 18:00",
        "Ежедневно 18:00"
    ),
    row!(
        "Daily Chief of Staff",
        "日々の秘書長",
        "데일리 비서실장",
        "Täglicher Stabschef",
        "Chef de cabinet quotidien",
        "Jefe de gabinete diario",
        "Chefe de gabinete diário",
        "Ежедневный ассистент"
    ),
    row!(
        "Default",
        "既定",
        "기본값",
        "Standard",
        "Par défaut",
        "Predeterminado",
        "Padrão",
        "По умолчанию"
    ),
    row!(
        "Delegate code work",
        "コード作業を委任",
        "코드 작업 위임",
        "Code-Arbeit delegieren",
        "Déléguer le travail de code",
        "Delegar trabajo de código",
        "Delegar trabalho de código",
        "Делегировать работу с кодом"
    ),
    row!(
        "Delete Bot",
        "Bot を削除",
        "Bot 삭제",
        "Bot löschen",
        "Supprimer le Bot",
        "Eliminar Bot",
        "Excluir Bot",
        "Удалить Bot"
    ),
    row!(
        "Delete Group",
        "グループを削除",
        "그룹 삭제",
        "Gruppe löschen",
        "Supprimer le groupe",
        "Eliminar grupo",
        "Excluir grupo",
        "Удалить группу"
    ),
    row!(
        "Delete this group chat?",
        "このグループチャットを削除しますか？",
        "이 그룹 채팅을 삭제하시겠습니까?",
        "Diesen Gruppenchat löschen?",
        "Supprimer cette discussion de groupe ?",
        "¿Eliminar este chat grupal?",
        "Excluir este chat em grupo?",
        "Удалить этот групповой чат?"
    ),
    row!(
        "Details",
        "詳細",
        "세부 정보",
        "Details",
        "Détails",
        "Detalles",
        "Detalhes",
        "Детали"
    ),
    row!(
        "Discovering models…",
        "モデルを検出中…",
        "모델 검색 중…",
        "Modelle werden gesucht…",
        "Découverte des modèles…",
        "Descubriendo modelos…",
        "Descobrindo modelos…",
        "Поиск моделей…"
    ),
    row!(
        "Distill & Apply",
        "抽出して適用",
        "추출 및 적용",
        "Extrahieren & anwenden",
        "Distiller et appliquer",
        "Destilar y aplicar",
        "Destilar e aplicar",
        "Извлечь и применить"
    ),
    row!(
        "Distill durable facts from past human-authored sessions.",
        "過去の会話セッションから長期的に役立つ事実を抽出します。",
        "과거 대화 세션에서 오래 유지할 핵심 정보를 추출합니다.",
        "Extrahiere dauerhafte Fakten aus vergangenen Sitzungen.",
        "Extrayez les faits durables des sessions passées.",
        "Destila hechos duraderos de sesiones pasadas.",
        "Extraia fatos duradouros de sessões anteriores.",
        "Извлеките важные факты из прошлых диалогов."
    ),
    row!(
        "Done",
        "完了",
        "완료",
        "Fertig",
        "Terminé",
        "Listo",
        "Concluído",
        "Готово"
    ),
    row!(
        "Drag 3D · Scroll · Click",
        "3D ドラッグ · スクロール · クリック",
        "3D 드래그 · 스크롤 · 클릭",
        "3D ziehen · Scrollen · Klicken",
        "Glisser 3D · Défiler · Cliquer",
        "Arrastra 3D · Desplaza · Haz clic",
        "Arraste 3D · Role · Clique",
        "Вращайте 3D · Прокрутка · Клик"
    ),
    row!(
        "Drag to rotate 3D · Scroll to browse · Click any Bot to adopt",
        "ドラッグで 3D 回転 · スクロールで閲覧 · Bot をクリックして迎える",
        "드래그하여 3D 회전 · 스크롤하여 탐색 · Bot을 클릭해 입양",
        "Ziehen zum 3D-Drehen · Scrollen zum Stöbern · Bot anklicken zum Adoptieren",
        "Glisser pour pivoter en 3D · Défiler · Cliquer sur un Bot pour l'adopter",
        "Arrastra para rotar en 3D · Desplaza · Haz clic en un Bot para adoptarlo",
        "Arraste para girar em 3D · Role · Clique em um Bot para adotar",
        "Перетащите для вращения 3D · Прокрутите · Нажмите на Bot, чтобы выбрать"
    ),
    row!(
        "Drag to rotate 3D · Scroll · Click to pick",
        "ドラッグで 3D 回転 · スクロール · クリックで選択",
        "드래그하여 3D 회전 · 스크롤 · 클릭하여 선택",
        "Ziehen zum 3D-Drehen · Scrollen · Klicken zum Auswählen",
        "Glisser pour pivoter en 3D · Défiler · Cliquer pour choisir",
        "Arrastra para rotar en 3D · Desplaza · Haz clic para elegir",
        "Arraste para girar em 3D · Role · Clique para escolher",
        "Вращайте 3D · Прокрутите · Нажмите для выбора"
    ),
    row!(
        "Drifted",
        "差分あり",
        "변경 감지됨",
        "Abgewichen",
        "Modifié",
        "Desincronizado",
        "Alterado",
        "Изменён"
    ),
    row!(
        "Edit",
        "編集",
        "편집",
        "Bearbeiten",
        "Modifier",
        "Editar",
        "Editar",
        "Изменить"
    ),
    row!(
        "Emerald",
        "エメラルド",
        "에메랄드",
        "Smaragd",
        "Émeraude",
        "Esmeralda",
        "Esmeralda",
        "Изумрудный"
    ),
    row!(
        "Emoji",
        "絵文字",
        "이모지",
        "Emoji",
        "Émoji",
        "Emoji",
        "Emoji",
        "Эмодзи"
    ),
    row!(
        "Empty folder",
        "空のフォルダー",
        "빈 폴더",
        "Leerer Ordner",
        "Dossier vide",
        "Carpeta vacía",
        "Pasta vazia",
        "Пустая папка"
    ),
    row!(
        "Enabled",
        "有効",
        "활성화됨",
        "Aktiviert",
        "Activé",
        "Activado",
        "Ativado",
        "Включено"
    ),
    row!(
        "Engineering Partner",
        "エンジニアリングパートナー",
        "엔지니어링 파트너",
        "Engineering-Partner",
        "Partenaire d'ingénierie",
        "Compañero de ingeniería",
        "Parceiro de engenharia",
        "Инженерный партнёр"
    ),
    row!(
        "Enter both a routine title and instructions.",
        "ルーチン名と指示内容の両方を入力してください。",
        "루틴 제목과 지시 내용을 모두 입력하세요.",
        "Gib sowohl einen Routinetitel als auch Anweisungen ein.",
        "Veuillez saisir un titre et des instructions pour la routine.",
        "Introduce tanto el título como las instrucciones de la rutina.",
        "Informe o título e as instruções da rotina.",
        "Укажите название задачи и инструкции."
    ),
    row!(
        "Every 6h",
        "6時間ごと",
        "6시간마다",
        "Alle 6 Std.",
        "Toutes les 6h",
        "Cada 6 h",
        "A cada 6h",
        "Каждые 6 ч"
    ),
    row!(
        "Every hour",
        "毎時",
        "매시간",
        "Stündlich",
        "Chaque heure",
        "Cada hora",
        "A cada hora",
        "Каждый час"
    ),
    row!(
        "Export",
        "エクスポート",
        "내보내기",
        "Exportieren",
        "Exporter",
        "Exportar",
        "Exportar",
        "Экспорт"
    ),
    row!(
        "Filter bots to add…",
        "追加する Bot を検索…",
        "추가할 Bot 필터링…",
        "Bots zum Hinzufügen filtern…",
        "Filtrer les Bots à ajouter…",
        "Filtrar Bots para añadir…",
        "Filtrar Bots para adicionar…",
        "Фильтр Bot для добавления…"
    ),
    row!(
        "Filter models…",
        "モデルを検索…",
        "모델 필터링…",
        "Modelle filtern…",
        "Filtrer les modèles…",
        "Filtrar modelos…",
        "Filtrar modelos…",
        "Фильтр моделей…"
    ),
    row!(
        "Fox",
        "キツネ",
        "여우",
        "Fuchs",
        "Renard",
        "Zorro",
        "Raposa",
        "Лиса"
    ),
    row!(
        "Group Members",
        "グループメンバー",
        "그룹 멤버",
        "Gruppenmitglieder",
        "Membres du groupe",
        "Miembros del grupo",
        "Membros do grupo",
        "Участники группы"
    ),
    row!(
        "Group Settings",
        "グループ設定",
        "그룹 설정",
        "Gruppeneinstellungen",
        "Paramètres du groupe",
        "Ajustes del grupo",
        "Configurações do grupo",
        "Настройки группы"
    ),
    row!(
        "Group name",
        "グループ名",
        "그룹 이름",
        "Gruppenname",
        "Nom du groupe",
        "Nombre del grupo",
        "Nome do grupo",
        "Название группы"
    ),
    row!(
        "Groups",
        "グループ",
        "그룹",
        "Gruppen",
        "Groupes",
        "Grupos",
        "Grupos",
        "Группы"
    ),
    row!(
        "Hide JSON",
        "JSON を隠す",
        "JSON 숨기기",
        "JSON ausblenden",
        "Masquer le JSON",
        "Ocultar JSON",
        "Ocultar JSON",
        "Скрыть JSON"
    ),
    row!(
        "High Autonomy",
        "高自律",
        "높은 자율성",
        "Hohe Autonomie",
        "Haute autonomie",
        "Alta autonomía",
        "Alta autonomia",
        "Высокая автономность"
    ),
    row!(
        "Home Workspace",
        "ホームワークスペース",
        "홈 워크스페이스",
        "Home-Arbeitsbereich",
        "Espace personnel",
        "Espacio principal",
        "Espaço principal",
        "Домашняя папка"
    ),
    row!(
        "Hourly",
        "毎時",
        "매시간",
        "Stündlich",
        "Toutes les heures",
        "Cada hora",
        "De hora em hora",
        "Ежечасно"
    ),
    row!(
        "Identity & Behavior",
        "アイデンティティと振る舞い",
        "정체성 및 동작",
        "Identität & Verhalten",
        "Identité et comportement",
        "Identidad y comportamiento",
        "Identidade e comportamento",
        "Личность и поведение"
    ),
    row!(
        "Idle",
        "待機中",
        "유휴",
        "Inaktiv",
        "Inactif",
        "Inactivo",
        "Ocioso",
        "Ожидание"
    ),
    row!(
        "Idle Bots Cleanup",
        "休眠 Bot の整理",
        "유휴 Bot 정리",
        "Inaktive Bots aufräumen",
        "Nettoyage des Bots inactifs",
        "Limpieza de Bots inactivos",
        "Limpeza de Bots ociosos",
        "Очистка неактивных Bot"
    ),
    row!(
        "Image",
        "画像",
        "이미지",
        "Bild",
        "Image",
        "Imagen",
        "Imagem",
        "Изображение"
    ),
    row!(
        "In 1 hour",
        "1時間後",
        "1시간 후",
        "In 1 Stunde",
        "Dans 1 heure",
        "En 1 hora",
        "Em 1 hora",
        "Через 1 час"
    ),
    row!(
        "Indigo",
        "インディゴ",
        "인디고",
        "Indigo",
        "Indigo",
        "Índigo",
        "Índigo",
        "Индиго"
    ),
    row!(
        "Initializing workspace and memory",
        "ワークスペースとメモリを初期化中",
        "워크스페이스 및 메모리 초기화 중",
        "Arbeitsbereich und Speicher werden initialisiert",
        "Initialisation de l'espace de travail et de la mémoire",
        "Inicializando espacio de trabajo y memoria",
        "Inicializando espaço de trabalho e memória",
        "Инициализация рабочей области и памяти"
    ),
    row!(
        "Inspect MEMORY.md, SOUL.md & topic notes",
        "MEMORY.md・SOUL.md・トピックノートを確認",
        "MEMORY.md, SOUL.md 및 주제 노트 확인",
        "MEMORY.md, SOUL.md & Themennotizen ansehen",
        "Consulter MEMORY.md, SOUL.md et les notes",
        "Explorar MEMORY.md, SOUL.md y notas de tema",
        "Inspecionar MEMORY.md, SOUL.md e notas de tópico",
        "Просмотр MEMORY.md, SOUL.md и заметок"
    ),
    row!(
        "JSON", "JSON", "JSON", "JSON", "JSON", "JSON", "JSON", "JSON"
    ),
    row!(
        "Keep saved",
        "保存済みを維持",
        "저장본 유지",
        "Gespeicherte behalten",
        "Garder la sauvegarde",
        "Mantener guardado",
        "Manter salvo",
        "Оставить сохранённое"
    ),
    row!(
        "Lead",
        "リード",
        "리드",
        "Leitung",
        "Principal",
        "Líder",
        "Líder",
        "Ведущий"
    ),
    row!(
        "Lead Bot",
        "リード Bot",
        "리드 Bot",
        "Leitender Bot",
        "Bot principal",
        "Bot líder",
        "Bot líder",
        "Ведущий Bot"
    ),
    row!(
        "Leave all unchecked to allow workspace access as needed, or pick specific projects.",
        "すべて未選択のままにすると必要に応じてアクセスを許可します。特定のプロジェクトを選ぶこともできます。",
        "모두 선택 해제하면 필요에 따라 접근을 허용하며, 특정 프로젝트만 지정할 수도 있습니다.",
        "Lasse alle abgewählt für bedarfsweisen Zugriff oder wähle bestimmte Projekte aus.",
        "Laissez tout décoché pour autoriser l'accès selon les besoins, ou choisissez des projets précis.",
        "Deja todo sin marcar para permitir acceso según sea necesario, o elige proyectos específicos.",
        "Deixe tudo desmarcado para permitir acesso conforme necessário, ou escolha projetos específicos.",
        "Оставьте всё неотмеченным для доступа по необходимости или выберите конкретные проекты."
    ),
    row!(
        "Library",
        "ライブラリ",
        "라이브러리",
        "Bibliothek",
        "Bibliothèque",
        "Biblioteca",
        "Biblioteca",
        "Библиотека"
    ),
    row!(
        "Loading available Agents & models…",
        "利用可能なエージェントとモデルを読み込み中…",
        "사용 가능한 에이전트 및 모델 불러오는 중…",
        "Verfügbare Agenten & Modelle werden geladen…",
        "Chargement des agents et modèles disponibles…",
        "Cargando agentes y modelos disponibles…",
        "Carregando agentes e modelos disponíveis…",
        "Загрузка доступных агентов и моделей…"
    ),
    row!(
        "Local",
        "ローカル",
        "로컬",
        "Lokal",
        "Local",
        "Local",
        "Local",
        "Локально"
    ),
    row!(
        "Look Around",
        "定期見回り",
        "주변 살피기",
        "Umschauen",
        "Veille proactive",
        "Exploración",
        "Olhar ao redor",
        "Обзор"
    ),
    row!(
        "Make Lead",
        "リードに設定",
        "리드로 지정",
        "Als Leitung festlegen",
        "Définir comme principal",
        "Hacer líder",
        "Tornar líder",
        "Сделать ведущим"
    ),
    row!(
        "Mark resolved",
        "解決済みにする",
        "해결됨으로 표시",
        "Als gelöst markieren",
        "Marquer comme résolu",
        "Marcar como resuelto",
        "Marcar como resolvido",
        "Отметить решённым"
    ),
    row!(
        "Mascot",
        "マスコット",
        "마스코트",
        "Maskottchen",
        "Mascotte",
        "Mascota",
        "Mascote",
        "Маскот"
    ),
    row!(
        "Member Libraries",
        "メンバーのライブラリ",
        "멤버 라이브러리",
        "Mitglieder-Bibliotheken",
        "Bibliothèques des membres",
        "Bibliotecas de miembros",
        "Bibliotecas dos membros",
        "Библиотеки участников"
    ),
    row!(
        "Members",
        "メンバー",
        "멤버",
        "Mitglieder",
        "Membres",
        "Miembros",
        "Membros",
        "Участники"
    ),
    row!(
        "Memory & DREAM",
        "メモリと DREAM",
        "메모리 및 DREAM",
        "Speicher & DREAM",
        "Mémoire et DREAM",
        "Memoria y DREAM",
        "Memória e DREAM",
        "Память и DREAM"
    ),
    row!(
        "Memory note cannot be empty.",
        "メモリノートを入力してください。",
        "메모리 노트는 비워 둘 수 없습니다.",
        "Die Speichernotiz darf nicht leer sein.",
        "La note de mémoire ne peut pas être vide.",
        "La nota de memoria no puede estar vacía.",
        "A nota de memória não pode ficar vazia.",
        "Заметка памяти не может быть пустой."
    ),
    row!(
        "Mention @Bot to address a specialist, or @everyone to collaborate together.",
        "@Bot で特定の担当に呼びかけるか、@everyone で全員と協力できます。",
        "@Bot으로 특정 전문가를 호출하거나 @everyone으로 함께 협업하세요.",
        "Erwähne @Bot für einen Spezialisten oder @everyone für gemeinsame Zusammenarbeit.",
        "Mentionnez @Bot pour solliciter un spécialiste, ou @everyone pour collaborer ensemble.",
        "Menciona @Bot para dirigirte a un especialista, o @everyone para colaborar juntos.",
        "Mencione @Bot para falar com um especialista ou @everyone para colaborar juntos.",
        "Упомяните @Bot для обращения к специалисту или @everyone для совместной работы."
    ),
    row!(
        "Message group (use @Bot or @everyone)…",
        "グループに送信（@Bot または @everyone を使用）…",
        "그룹에 메시지 보내기 (@Bot 또는 @everyone 사용)…",
        "Nachricht an Gruppe (@Bot oder @everyone verwenden)…",
        "Message au groupe (@Bot ou @everyone)…",
        "Mensaje al grupo (usa @Bot o @everyone)…",
        "Mensagem ao grupo (use @Bot ou @everyone)…",
        "Сообщение в группу (@Bot или @everyone)…"
    ),
    row!(
        "Mode",
        "モード",
        "모드",
        "Modus",
        "Mode",
        "Modo",
        "Modo",
        "Режим"
    ),
    row!(
        "Model",
        "モデル",
        "모델",
        "Modell",
        "Modèle",
        "Modelo",
        "Modelo",
        "Модель"
    ),
    row!(
        "Name your companion",
        "相棒に名前を付ける",
        "동반자 이름 짓기",
        "Gib deinem Begleiter einen Namen",
        "Nommez votre compagnon",
        "Nombra a tu compañero",
        "Dê um nome ao seu companheiro",
        "Назовите своего помощника"
    ),
    row!(
        "Needs you",
        "確認待ち",
        "확인 필요",
        "Braucht dich",
        "Action requise",
        "Te necesita",
        "Precisa de você",
        "Требует внимания"
    ),
    row!(
        "New",
        "新規",
        "새로 만들기",
        "Neu",
        "Nouveau",
        "Nuevo",
        "Novo",
        "Новый"
    ),
    row!(
        "New Bot",
        "新しい Bot",
        "새 Bot",
        "Neuer Bot",
        "Nouveau Bot",
        "Nuevo Bot",
        "Novo Bot",
        "Новый Bot"
    ),
    row!(
        "New Group",
        "新規グループ",
        "새 그룹",
        "Neue Gruppe",
        "Nouveau groupe",
        "Nuevo grupo",
        "Novo grupo",
        "Новая группа"
    ),
    row!(
        "New Group Chat",
        "新しいグループチャット",
        "새 그룹 채팅",
        "Neuer Gruppenchat",
        "Nouveau groupe de discussion",
        "Nuevo chat grupal",
        "Novo chat em grupo",
        "Новый групповой чат"
    ),
    row!(
        "New Topic Note",
        "新しいトピックノート",
        "새 주제 노트",
        "Neue Themennotiz",
        "Nouvelle note de sujet",
        "Nueva nota de tema",
        "Nova nota de tópico",
        "Новая заметка по теме"
    ),
    row!(
        "New chat",
        "新しいチャット",
        "새 대화",
        "Neuer Chat",
        "Nouveau chat",
        "Nuevo chat",
        "Novo chat",
        "Новый чат"
    ),
    row!(
        "New routine prompt",
        "新しいルーチンを作成",
        "새 루틴 프롬프트",
        "Neue Routine-Anweisung",
        "Nouvelle consigne de routine",
        "Nueva instrucción de rutina",
        "Novo prompt de rotina",
        "Новая регулярная задача"
    ),
    row!(
        "No Agents or model providers configured yet. Configure a provider or sign in to an Agent in Settings.",
        "エージェントやモデルプロバイダーが未設定です。設定でプロバイダーを構成するか、エージェントにサインインしてください。",
        "설정된 에이전트나 모델 프로바이더가 아직 없습니다. 설정에서 프로바이더를 구성하거나 에이전트에 로그인하세요.",
        "Noch keine Agenten oder Modellanbieter konfiguriert. Konfiguriere einen Anbieter oder melde dich in den Einstellungen bei einem Agenten an.",
        "Aucun agent ni fournisseur de modèle configuré. Configurez un fournisseur ou connectez-vous à un agent dans les paramètres.",
        "Aún no hay agentes ni proveedores de modelos configurados. Configura un proveedor o inicia sesión en un agente en Ajustes.",
        "Nenhum agente ou provedor de modelo configurado ainda. Configure um provedor ou entre em um agente nas Configurações.",
        "Агенты и провайдеры моделей ещё не настроены. Настройте провайдера или войдите в агента в Настройках."
    ),
    row!(
        "No Bots yet",
        "まだ Bot がありません",
        "아직 Bot이 없습니다",
        "Noch keine Bots",
        "Aucun Bot pour le moment",
        "Aún no hay Bots",
        "Ainda não há Bots",
        "Пока нет Bot"
    ),
    row!(
        "No groups yet",
        "まだグループがありません",
        "아직 그룹이 없습니다",
        "Noch keine Gruppen",
        "Aucun groupe pour le moment",
        "Aún no hay grupos",
        "Ainda não há grupos",
        "Пока нет групп"
    ),
    row!(
        "No matches",
        "一致する項目がありません",
        "일치하는 항목이 없습니다",
        "Keine Treffer",
        "Aucun résultat",
        "Sin coincidencias",
        "Nenhum resultado",
        "Нет совпадений"
    ),
    row!(
        "No matching models under this provider.",
        "このプロバイダーに一致するモデルがありません。",
        "이 프로바이더에서 일치하는 모델이 없습니다.",
        "Keine passenden Modelle bei diesem Anbieter.",
        "Aucun modèle correspondant pour ce fournisseur.",
        "No hay modelos coincidentes en este proveedor.",
        "Nenhum modelo correspondente neste provedor.",
        "Нет подходящих моделей у этого провайдера."
    ),
    row!(
        "No repositories added yet.",
        "リポジトリがまだ追加されていません。",
        "아직 추가된 저장소가 없습니다.",
        "Noch keine Repositories hinzugefügt.",
        "Aucun dépôt ajouté pour le moment.",
        "Aún no se han añadido repositorios.",
        "Nenhum repositório adicionado ainda.",
        "Репозитории ещё не добавлены."
    ),
    row!(
        "No routines yet. Add one here or ask the Bot in chat.",
        "ルーチンはまだありません。ここで追加するか、チャットで Bot に依頼してください。",
        "아직 루틴이 없습니다. 여기에서 추가하거나 채팅에서 Bot에게 요청하세요.",
        "Noch keine Routinen. Füge hier eine hinzu oder bitte den Bot im Chat.",
        "Aucune routine pour le moment. Ajoutez-en une ici ou demandez au Bot dans le chat.",
        "Aún no hay rutinas. Añade una aquí o pídeselo al Bot en el chat.",
        "Ainda não há rotinas. Adicione uma aqui ou peça ao Bot no chat.",
        "Регулярных задач пока нет. Добавьте здесь или попросите Bot в чате."
    ),
    row!(
        "No topic notes yet.",
        "トピックノートはまだありません。",
        "아직 주제 노트가 없습니다.",
        "Noch keine Themennotizen.",
        "Aucune note de sujet pour le moment.",
        "Aún no hay notas de tema.",
        "Ainda não há notas de tópico.",
        "Заметок по темам пока нет."
    ),
    row!(
        "Obsidian",
        "オブシディアン",
        "옵시디언",
        "Obsidian",
        "Obsidienne",
        "Obsidiana",
        "Obsidiana",
        "Обсидиан"
    ),
    row!(
        "Off",
        "オフ",
        "끔",
        "Aus",
        "Désactivé",
        "Desactivado",
        "Desligado",
        "Выкл"
    ),
    row!(
        "On", "オン", "켬", "Ein", "Activé", "Activado", "Ligado", "Вкл"
    ),
    row!(
        "One line on what it helps you with (optional)",
        "手伝ってほしい内容を一言で（任意）",
        "도움을 받을 내용을 한 줄로 입력 (선택)",
        "Kurzbeschreibung, wobei er dir hilft (optional)",
        "Une ligne sur ce qu'il vous aide à faire (facultatif)",
        "Una línea sobre en qué te ayuda (opcional)",
        "Uma linha sobre no que ele ajuda você (opcional)",
        "В одной строке: чем он помогает (необязательно)"
    ),
    row!(
        "One-shot",
        "1回のみ",
        "1회 실행",
        "Einmalig",
        "Une seule fois",
        "Una vez",
        "Uma vez",
        "Однократно"
    ),
    row!(
        "Online",
        "オンライン",
        "온라인",
        "Online",
        "En ligne",
        "En línea",
        "Online",
        "В сети"
    ),
    row!(
        "Optional group name (auto-named from members if blank)",
        "グループ名（任意・空欄ならメンバー名から自動命名）",
        "그룹 이름 (선택 · 비워 두면 멤버 이름으로 자동 생성)",
        "Optionaler Gruppenname (leer = automatisch aus Mitgliedern)",
        "Nom du groupe facultatif (nommé automatiquement si vide)",
        "Nombre de grupo opcional (se genera con los miembros si está vacío)",
        "Nome do grupo opcional (gerado dos membros se vazio)",
        "Название группы (необязательно, по умолчанию из участников)"
    ),
    row!(
        "Options",
        "オプション",
        "옵션",
        "Optionen",
        "Options",
        "Opciones",
        "Opções",
        "Параметры"
    ),
    row!(
        "Or start from a role",
        "または役割テンプレートから開始",
        "또는 역할 템플릿으로 시작",
        "Oder mit einer Rolle starten",
        "Ou commencer par un rôle",
        "O empieza desde un rol",
        "Ou comece por um papel",
        "Или начните с роли"
    ),
    row!(
        "Otter",
        "カワウソ",
        "수달",
        "Otter",
        "Loutre",
        "Nutria",
        "Lontra",
        "Выдра"
    ),
    row!(
        "Owl",
        "フクロウ",
        "부엉이",
        "Eule",
        "Hibou",
        "Búho",
        "Coruja",
        "Сова"
    ),
    row!(
        "Pause",
        "一時停止",
        "일시 중지",
        "Pausieren",
        "Mettre en pause",
        "Pausar",
        "Pausar",
        "Пауза"
    ),
    row!(
        "Pause all",
        "すべて一時停止",
        "모두 일시 중지",
        "Alle pausieren",
        "Tout mettre en pause",
        "Pausar todo",
        "Pausar tudo",
        "Приостановить всех"
    ),
    row!(
        "Paused",
        "一時停止中",
        "일시 중지됨",
        "Pausiert",
        "En pause",
        "En pausa",
        "Pausado",
        "На паузе"
    ),
    row!(
        "Pending next turn",
        "次のターンから適用",
        "다음 턴에 적용 예정",
        "Ab dem nächsten Zug aktiv",
        "Actif au prochain tour",
        "Pendiente para el próximo turno",
        "Pendente para o próximo turno",
        "Применится со следующего хода"
    ),
    row!(
        "Periodically checks workspace signals and surfaces highlights.",
        "ワークスペースの変化を定期的に確認し、重要な動きを知らせます。",
        "워크스페이스 신호를 주기적으로 확인하고 주요 변경 사항을 알려줍니다.",
        "Prüft regelmäßig Arbeitsbereich-Signale und hebt Wichtiges hervor.",
        "Vérifie périodiquement les signaux de l'espace de travail et remonte l'essentiel.",
        "Revisa periódicamente las señales del espacio de trabajo y destaca lo importante.",
        "Verifica periodicamente sinais do espaço de trabalho e destaca novidades.",
        "Периодически проверяет рабочую область и выделяет важное."
    ),
    row!(
        "Permanently delete this Bot and its memory?",
        "この Bot とその記憶を完全に削除しますか？",
        "이 Bot과 메모리를 영구적으로 삭제하시겠습니까?",
        "Diesen Bot und seinen Speicher dauerhaft löschen?",
        "Supprimer définitivement ce Bot et sa mémoire ?",
        "¿Eliminar permanentemente este Bot y su memoria?",
        "Excluir permanentemente este Bot e sua memória?",
        "Удалить этого Bot и его память навсегда?"
    ),
    row!(
        "Persistent specialist AI teammates with long-term memory, routines, and group collaboration. Click any Bot above to begin.",
        "長期記憶・ルーチン・グループ協働を備えた専門 AI チームメイト。上の Bot をクリックして始めましょう。",
        "장기 기억, 루틴, 그룹 협업 기능을 갖춘 전문 AI 팀원입니다. 위의 Bot을 클릭해 시작하세요.",
        "Dauerhafte spezialisierte KI-Teamkollegen mit Langzeitgedächtnis, Routinen und Gruppenarbeit. Klicke oben auf einen Bot, um zu starten.",
        "Coéquipiers IA spécialisés avec mémoire longue durée, routines et collaboration de groupe. Cliquez sur un Bot ci-dessus pour commencer.",
        "Compañeros de IA especializados con memoria a largo plazo, rutinas y colaboración grupal. Haz clic en cualquier Bot arriba para empezar.",
        "Colegas de IA especializados com memória de longo prazo, rotinas e colaboração em grupo. Clique em qualquer Bot acima para começar.",
        "Постоянные ИИ-помощники с долгосрочной памятью, регулярными задачами и групповой работой. Нажмите на любого Bot выше, чтобы начать."
    ),
    row!(
        "Pick a companion",
        "相棒を選ぶ",
        "동반자 선택",
        "Wähle einen Begleiter",
        "Choisissez un compagnon",
        "Elige un compañero",
        "Escolha um companheiro",
        "Выберите помощника"
    ),
    row!(
        "Pin",
        "ピン留め",
        "고정",
        "Anheften",
        "Épingler",
        "Fijar",
        "Fixar",
        "Закрепить"
    ),
    row!(
        "Pinned",
        "ピン留め",
        "고정됨",
        "Angeheftet",
        "Épinglés",
        "Fijados",
        "Fixados",
        "Закреплённые"
    ),
    row!(
        "Plum",
        "プラム",
        "플럼",
        "Pflaume",
        "Prune",
        "Ciruela",
        "Ameixa",
        "Сливовый"
    ),
    row!(
        "Preset Avatars",
        "プリセットアバター",
        "프리셋 아바타",
        "Voreingestellte Avatare",
        "Avatars prédéfinis",
        "Avatares predefinidos",
        "Avatares predefinidos",
        "Готовые аватары"
    ),
    row!(
        "Preview",
        "プレビュー",
        "미리보기",
        "Vorschau",
        "Aperçu",
        "Vista previa",
        "Pré-visualizar",
        "Предпросмотр"
    ),
    row!(
        "Profile saved.",
        "プロフィールを保存しました。",
        "프로필이 저장되었습니다.",
        "Profil gespeichert.",
        "Profil enregistré.",
        "Perfil guardado.",
        "Perfil salvo.",
        "Профиль сохранён."
    ),
    row!(
        "Projects",
        "プロジェクト",
        "프로젝트",
        "Projekte",
        "Projets",
        "Proyectos",
        "Projetos",
        "Проекты"
    ),
    row!(
        "Projects · All",
        "プロジェクト · すべて",
        "프로젝트 · 전체",
        "Projekte · Alle",
        "Projets · Tous",
        "Proyectos · Todos",
        "Projetos · Todos",
        "Проекты · Все"
    ),
    row!(
        "Provider",
        "プロバイダー",
        "프로바이더",
        "Anbieter",
        "Fournisseur",
        "Proveedor",
        "Provedor",
        "Провайдер"
    ),
    row!(
        "Provider / Auth",
        "プロバイダー / 認証",
        "프로바이더 / 인증",
        "Anbieter / Auth",
        "Fournisseur / Auth",
        "Proveedor / Auth",
        "Provedor / Auth",
        "Провайдер / Вход"
    ),
    row!(
        "Ready to chat",
        "チャットできます",
        "대화 준비 완료",
        "Bereit zum Chatten",
        "Prêt à discuter",
        "Listo para chatear",
        "Pronto para conversar",
        "Готов к чату"
    ),
    row!(
        "Refresh",
        "更新",
        "새로고침",
        "Aktualisieren",
        "Actualiser",
        "Actualizar",
        "Atualizar",
        "Обновить"
    ),
    row!(
        "Reply style",
        "返信スタイル",
        "응답 스타일",
        "Antwortstil",
        "Style de réponse",
        "Estilo de respuesta",
        "Estilo de resposta",
        "Стиль ответов"
    ),
    row!(
        "Research Analyst",
        "リサーチアナリスト",
        "리서치 애널리스트",
        "Recherche-Analyst",
        "Analyste de recherche",
        "Analista de investigación",
        "Analista de pesquisa",
        "Аналитик-исследователь"
    ),
    row!(
        "Resume",
        "再開",
        "재개",
        "Fortsetzen",
        "Reprendre",
        "Reanudar",
        "Retomar",
        "Возобновить"
    ),
    row!(
        "Review your current memory and suggest what we should remember",
        "現在の長期記憶を確認し、覚えておくべきことを提案して",
        "현재 장기 메모리를 검토하고 기억해 둘 내용을 제안해 줘",
        "Prüfe deinen aktuellen Speicher und schlage vor, was wir uns merken sollten",
        "Examine ta mémoire actuelle et suggère ce que nous devrions retenir",
        "Revisa tu memoria actual y sugiere qué deberíamos recordar",
        "Revise sua memória atual e sugira o que devemos lembrar",
        "Просмотри текущую память и предложи, что стоит запомнить"
    ),
    row!(
        "Robot",
        "ロボット",
        "로봇",
        "Roboter",
        "Robot",
        "Robot",
        "Robô",
        "Робот"
    ),
    row!(
        "Rose",
        "ローズ",
        "로즈",
        "Rose",
        "Rose",
        "Rosa",
        "Rosa",
        "Розовый"
    ),
    row!(
        "Routine created.",
        "ルーチンを作成しました。",
        "루틴이 생성되었습니다.",
        "Routine erstellt.",
        "Routine créée.",
        "Rutina creada.",
        "Rotina criada.",
        "Задача создана."
    ),
    row!(
        "Routine name (e.g. Morning briefing)",
        "ルーチン名（例：朝のブリーフィング）",
        "루틴 이름 (예: 아침 브리핑)",
        "Routinename (z. B. Morgen-Briefing)",
        "Nom de la routine (ex. Briefing matinal)",
        "Nombre de la rutina (ej. Resumen matutino)",
        "Nome da rotina (ex.: Resumo matinal)",
        "Название задачи (напр., Утренний брифинг)"
    ),
    row!(
        "Routines",
        "ルーチン",
        "루틴",
        "Routinen",
        "Routines",
        "Rutinas",
        "Rotinas",
        "Регулярные задачи"
    ),
    row!(
        "Routing",
        "ルーティング",
        "라우팅",
        "Routing",
        "Routage",
        "Enrutamiento",
        "Roteamento",
        "Маршрутизация"
    ),
    row!(
        "Runs morning briefings, coordinates fellow Bots, and keeps priorities clear.",
        "朝のブリーフィングを実行し、仲間の Bot と連携して優先事項を整理します。",
        "아침 브리핑을 진행하고 동료 Bot과 협업하며 우선순위를 명확히 유지합니다.",
        "Erstellt Morgen-Briefings, koordiniert andere Bots und hält Prioritäten klar.",
        "Prépare les briefings matinaux, coordonne les autres Bots et clarifie les priorités.",
        "Prepara resúmenes matutinos, coordina a otros Bots y mantiene claras las prioridades.",
        "Conduz resumos matinais, coordena outros Bots e mantém as prioridades claras.",
        "Проводит утренние брифинги, координирует других Bot и держит приоритеты в фокусе."
    ),
    row!(
        "Runtime backend is not ready.",
        "ランタイムバックエンドの準備ができていません。",
        "런타임 백엔드가 아직 준비되지 않았습니다.",
        "Das Laufzeit-Backend ist noch nicht bereit.",
        "Le backend d'exécution n'est pas prêt.",
        "El backend de ejecución no está listo.",
        "O backend de execução não está pronto.",
        "Бэкенд выполнения ещё не готов."
    ),
    row!(
        "Runtime options",
        "実行オプション",
        "런타임 옵션",
        "Laufzeitoptionen",
        "Options d'exécution",
        "Opciones de ejecución",
        "Opções de execução",
        "Параметры запуска"
    ),
    row!(
        "SOUL.md was modified on disk.",
        "SOUL.md がディスク上で変更されました。",
        "디스크에서 SOUL.md가 수정되었습니다.",
        "SOUL.md wurde auf dem Datenträger geändert.",
        "SOUL.md a été modifié sur le disque.",
        "SOUL.md se modificó en el disco.",
        "SOUL.md foi modificado no disco.",
        "Файл SOUL.md был изменён на диске."
    ),
    row!(
        "Save",
        "保存",
        "저장",
        "Speichern",
        "Enregistrer",
        "Guardar",
        "Salvar",
        "Сохранить"
    ),
    row!(
        "Save name",
        "名前を保存",
        "이름 저장",
        "Namen speichern",
        "Enregistrer le nom",
        "Guardar nombre",
        "Salvar nome",
        "Сохранить имя"
    ),
    row!(
        "Saved.",
        "保存しました。",
        "저장되었습니다.",
        "Gespeichert.",
        "Enregistré.",
        "Guardado.",
        "Salvo.",
        "Сохранено."
    ),
    row!(
        "Saving…",
        "保存中…",
        "저장 중…",
        "Speichern…",
        "Enregistrement…",
        "Guardando…",
        "Salvando…",
        "Сохранение…"
    ),
    row!(
        "Say hi, delegate a task, or ask me to create routines and fellow Bots.",
        "気軽に挨拶したり、タスクを任せたり、ルーチンや仲間の Bot 作成を頼んでみてください。",
        "인사를 건네거나 작업을 맡기고, 루틴이나 동료 Bot 생성을 요청해 보세요.",
        "Sag Hallo, delegiere eine Aufgabe oder bitte mich, Routinen und weitere Bots zu erstellen.",
        "Dites bonjour, déléguez une tâche ou demandez-moi de créer des routines et d'autres Bots.",
        "Saluda, delega una tarea o pídeme que cree rutinas y otros Bots.",
        "Diga oi, delegue uma tarefa ou peça para criar rotinas e outros Bots.",
        "Поздоровайтесь, делегируйте задачу или попросите создать регулярные задачи и других Bot."
    ),
    row!(
        "Schedule a recurring check-in in chat",
        "チャットで定期チェックインを予約",
        "채팅에서 정기 체크인 예약",
        "Wiederkehrenden Check-in im Chat planen",
        "Planifier un point régulier dans le chat",
        "Programar una revisión recurrente en el chat",
        "Agendar um acompanhamento recorrente no chat",
        "Запланировать регулярную проверку в чате"
    ),
    row!(
        "Search bots & groups…",
        "Bot とグループを検索…",
        "Bot 및 그룹 검색…",
        "Bots & Gruppen suchen…",
        "Rechercher Bots et groupes…",
        "Buscar Bots y grupos…",
        "Pesquisar Bots e grupos…",
        "Поиск Bot и групп…"
    ),
    row!(
        "Select at least one Bot.",
        "少なくとも 1 つの Bot を選択してください。",
        "최소 한 개의 Bot을 선택하세요.",
        "Wähle mindestens einen Bot aus.",
        "Sélectionnez au moins un Bot.",
        "Selecciona al menos un Bot.",
        "Selecione pelo menos um Bot.",
        "Выберите хотя бы одного Bot."
    ),
    row!(
        "Select at least one project for direct workspace mode.",
        "直接ワークスペースモードでは少なくとも 1 つのプロジェクトを選択してください。",
        "직접 워크스페이스 모드에서는 프로젝트를 하나 이상 선택해야 합니다.",
        "Wähle mindestens ein Projekt für den direkten Arbeitsbereichsmodus aus.",
        "Sélectionnez au moins un projet pour le mode espace de travail direct.",
        "Selecciona al menos un proyecto para el modo de espacio de trabajo directo.",
        "Selecione pelo menos um projeto para o modo de espaço de trabalho direto.",
        "Выберите хотя бы один проект для прямого режима рабочей области."
    ),
    row!(
        "Select inactive Bots to archive. Their files remain untouched on disk.",
        "アーカイブする休眠 Bot を選択してください。ディスク上のファイルはそのまま残ります。",
        "보관할 유휴 Bot을 선택하세요. 디스크의 파일은 그대로 유지됩니다.",
        "Wähle inaktive Bots zum Archivieren. Ihre Dateien bleiben auf der Festplatte erhalten.",
        "Sélectionnez les Bots inactifs à archiver. Leurs fichiers restent intacts sur le disque.",
        "Selecciona Bots inactivos para archivar. Sus archivos permanecen intactos en el disco.",
        "Selecione Bots ociosos para arquivar. Seus arquivos permanecem intactos no disco.",
        "Выберите неактивных Bot для архивации. Их файлы на диске останутся нетронутыми."
    ),
    row!(
        "Set up a daily morning briefing routine for me",
        "毎朝のブリーフィング用ルーチンを設定して",
        "매일 아침 브리핑 루틴을 설정해 줘",
        "Richte mir eine tägliche Morgen-Briefing-Routine ein",
        "Configure-moi une routine de briefing matinal quotidienne",
        "Configúrame una rutina diaria de resumen matutino",
        "Configure para mim uma rotina diária de resumo matinal",
        "Настрой для меня ежедневную задачу утреннего брифинга"
    ),
    row!(
        "Sets how this Bot structures replies and summaries.",
        "この Bot の返信や要約の構成スタイルを設定します。",
        "이 Bot이 응답과 요약을 구성하는 방식을 설정합니다.",
        "Legt fest, wie dieser Bot Antworten und Zusammenfassungen gliedert.",
        "Définit comment ce Bot structure ses réponses et résumés.",
        "Define cómo este Bot estructura sus respuestas y resúmenes.",
        "Define como este Bot estrutura respostas e resumos.",
        "Задаёт стиль ответов и сводок этого Bot."
    ),
    row!(
        "Setup",
        "設定",
        "설정",
        "Einrichtung",
        "Configuration",
        "Configuración",
        "Configuração",
        "Настройка"
    ),
    row!(
        "Short role description",
        "短い役割の説明",
        "간단한 역할 설명",
        "Kurze Rollenbeschreibung",
        "Courte description du rôle",
        "Breve descripción del rol",
        "Breve descrição do papel",
        "Краткое описание роли"
    ),
    row!(
        "Sign in required in Settings",
        "設定でサインインが必要です",
        "설정에서 로그인이 필요합니다",
        "Anmeldung in den Einstellungen erforderlich",
        "Connexion requise dans les paramètres",
        "Inicio de sesión requerido en Ajustes",
        "Login necessário em Configurações",
        "Требуется вход в Настройках"
    ),
    row!(
        "Sky",
        "スカイ",
        "스카이",
        "Himmel",
        "Ciel",
        "Cielo",
        "Céu",
        "Небесный"
    ),
    row!(
        "Slate",
        "スレート",
        "슬레이트",
        "Schiefer",
        "Ardoise",
        "Pizarra",
        "Ardósia",
        "Грифельный"
    ),
    row!(
        "Spawn specialist Bot",
        "専門 Bot を作成",
        "전문 Bot 생성",
        "Spezialisten-Bot erstellen",
        "Créer un Bot spécialiste",
        "Crear Bot especialista",
        "Criar Bot especialista",
        "Создать Bot-специалиста"
    ),
    row!(
        "Specialist Bot",
        "専門 Bot",
        "전문 Bot",
        "Spezialisten-Bot",
        "Bot spécialiste",
        "Bot especialista",
        "Bot especialista",
        "Специализированный Bot"
    ),
    row!(
        "Standard",
        "標準",
        "표준",
        "Standard",
        "Standard",
        "Estándar",
        "Padrão",
        "Стандарт"
    ),
    row!(
        "Start fresh chat",
        "新しいチャットを開始",
        "새 대화 시작",
        "Neuen Chat starten",
        "Démarrer un nouveau chat",
        "Iniciar chat nuevo",
        "Iniciar novo chat",
        "Начать новый чат"
    ),
    row!(
        "Switch failed",
        "切替失敗",
        "전환 실패",
        "Wechsel fehlgeschlagen",
        "Échec du changement",
        "Error al cambiar",
        "Falha ao trocar",
        "Ошибка переключения"
    ),
    row!(
        "Switching…",
        "切替中…",
        "전환 중…",
        "Wechseln…",
        "Changement…",
        "Cambiando…",
        "Trocando…",
        "Переключение…"
    ),
    row!(
        "Synthesizes technical docs, benchmarks alternatives, and maintains topic notes.",
        "技術ドキュメントを整理し、代替案を比較してトピックノートを維持します。",
        "기술 문서를 정리하고 대안을 비교하며 주제 노트를 관리합니다.",
        "Fasst technische Dokumente zusammen, vergleicht Alternativen und pflegt Themennotizen.",
        "Synthétise la documentation technique, compare les alternatives et maintient les notes.",
        "Sintetiza documentación técnica, compara alternativas y mantiene notas de tema.",
        "Sintetiza documentação técnica, compara alternativas e mantém notas de tópico.",
        "Обобщает техническую документацию, сравнивает варианты и ведёт тематические заметки."
    ),
    row!(
        "Teal",
        "ティール",
        "틸",
        "Petrol",
        "Sarcelle",
        "Verde azulado",
        "Verde-azulado",
        "Бирюзовый"
    ),
    row!(
        "Temporarily unavailable",
        "一時的に利用できません",
        "일시적으로 사용할 수 없음",
        "Vorübergehend nicht verfügbar",
        "Temporairement indisponible",
        "Temporalmente no disponible",
        "Temporariamente indisponível",
        "Временно недоступно"
    ),
    row!(
        "Thinking",
        "思考",
        "사고",
        "Denken",
        "Réflexion",
        "Pensamiento",
        "Pensamento",
        "Размышление"
    ),
    row!(
        "Thinking depth",
        "思考の深さ",
        "사고 깊이",
        "Denktiefe",
        "Profondeur de réflexion",
        "Profundidad de pensamiento",
        "Profundidade de pensamento",
        "Глубина размышлений"
    ),
    row!(
        "This Bot is paused and won't run routines or background tasks.",
        "この Bot は一時停止中のため、ルーチンやバックグラウンドタスクを実行しません。",
        "이 Bot은 일시 중지되어 루틴이나 백그라운드 작업을 실행하지 않습니다.",
        "Dieser Bot ist pausiert und führt keine Routinen oder Hintergrundaufgaben aus.",
        "Ce Bot est en pause et n'exécute ni routines ni tâches en arrière-plan.",
        "Este Bot está en pausa y no ejecutará rutinas ni tareas en segundo plano.",
        "Este Bot está pausado e não executará rotinas nem tarefas em segundo plano.",
        "Этот Bot на паузе и не выполняет регулярные и фоновые задачи."
    ),
    row!(
        "This computer",
        "このコンピューター",
        "이 컴퓨터",
        "Dieser Computer",
        "Cet ordinateur",
        "Este equipo",
        "Este computador",
        "Этот компьютер"
    ),
    row!(
        "To:",
        "宛先:",
        "받는 사람:",
        "An:",
        "À :",
        "Para:",
        "Para:",
        "Кому:"
    ),
    row!("Tone", "トーン", "어조", "Ton", "Ton", "Tono", "Tom", "Тон"),
    row!(
        "Topic Notes",
        "トピックノート",
        "주제 노트",
        "Themennotizen",
        "Notes de sujet",
        "Notas de tema",
        "Notas de tópico",
        "Заметки по темам"
    ),
    row!(
        "Topic title (e.g. Architecture Decisions)",
        "トピック名（例：アーキテクチャ決定）",
        "주제 제목 (예: 아키텍처 결정)",
        "Thementitel (z. B. Architekturentscheidungen)",
        "Titre du sujet (ex. Décisions d'architecture)",
        "Título del tema (ej. Decisiones de arquitectura)",
        "Título do tópico (ex.: Decisões de arquitetura)",
        "Название темы (напр., Архитектурные решения)"
    ),
    row!(
        "Tracks PRs, delegates focused fixes, and summarizes codebase changes.",
        "PR を追跡し、修正作業を委任してコードベースの変更点を要約します。",
        "PR을 추적하고 집중 수정을 위임하며 코드베이스 변경 사항을 요약합니다.",
        "Verfolgt PRs, delegiert gezielte Fixes und fasst Codebase-Änderungen zusammen.",
        "Suit les PR, délègue les correctifs ciblés et résume les changements du code.",
        "Sigue PRs, delega correcciones puntuales y resume cambios del código.",
        "Acompanha PRs, delega correções focadas e resume mudanças na base de código.",
        "Отслеживает PR, делегирует точечные исправления и резюмирует изменения в коде."
    ),
    row!(
        "Unable to resolve local memory file path.",
        "ローカルメモリファイルのパスを解決できませんでした。",
        "로컬 메모리 파일 경로를 확인할 수 없습니다.",
        "Lokaler Speicherdateipfad konnte nicht aufgelöst werden.",
        "Impossible de résoudre le chemin du fichier mémoire local.",
        "No se pudo resolver la ruta del archivo de memoria local.",
        "Não foi possível resolver o caminho do arquivo de memória local.",
        "Не удалось определить путь к локальному файлу памяти."
    ),
    row!(
        "Unavailable",
        "利用不可",
        "사용 불가",
        "Nicht verfügbar",
        "Indisponible",
        "No disponible",
        "Indisponível",
        "Недоступно"
    ),
    row!(
        "Unpin",
        "ピン解除",
        "고정 해제",
        "Lösen",
        "Désépingler",
        "Desfijar",
        "Desafixar",
        "Открепить"
    ),
    row!(
        "Unsupported",
        "非対応",
        "지원되지 않음",
        "Nicht unterstützt",
        "Non pris en charge",
        "No compatible",
        "Não suportado",
        "Не поддерживается"
    ),
    row!(
        "Up",
        "上へ",
        "위로",
        "Hoch",
        "Haut",
        "Subir",
        "Subir",
        "Вверх"
    ),
    row!(
        "Updated avatar",
        "アバターを更新しました",
        "아바타 업데이트됨",
        "Avatar aktualisiert",
        "Avatar mis à jour",
        "Avatar actualizado",
        "Avatar atualizado",
        "Аватар обновлён"
    ),
    row!(
        "Verifying…",
        "確認中…",
        "확인 중…",
        "Wird geprüft…",
        "Vérification…",
        "Verificando…",
        "Verificando…",
        "Проверка…"
    ),
    row!(
        "Vibex Bots",
        "Vibex Bots",
        "Vibex Bots",
        "Vibex Bots",
        "Vibex Bots",
        "Vibex Bots",
        "Vibex Bots",
        "Vibex Bots"
    ),
    row!(
        "Waiting",
        "待機中",
        "대기 중",
        "Wartend",
        "En attente",
        "Esperando",
        "Aguardando",
        "Ожидание"
    ),
    row!(
        "Warm & Detailed",
        "丁寧で詳細",
        "친절하고 상세함",
        "Freundlich & detailliert",
        "Chaleureux et détaillé",
        "Cálido y detallado",
        "Caloroso e detalhado",
        "Дружелюбно и подробно"
    ),
    row!(
        "What projects and workspace files can you access right now?",
        "現在アクセスできるプロジェクトとワークスペースファイルは何ですか？",
        "지금 접근할 수 있는 프로젝트와 워크스페이스 파일은 무엇인가요?",
        "Auf welche Projekte und Arbeitsbereichsdateien kannst du gerade zugreifen?",
        "À quels projets et fichiers d'espace de travail as-tu accès en ce moment ?",
        "¿A qué proyectos y archivos del espacio de trabajo puedes acceder ahora mismo?",
        "A quais projetos e arquivos de trabalho você pode acessar agora?",
        "К каким проектам и файлам рабочей области у тебя сейчас есть доступ?"
    ),
    row!(
        "What should this Bot do on each run?",
        "実行ごとにこの Bot に何をしてほしいですか？",
        "매 실행마다 이 Bot이 무엇을 해야 하나요?",
        "Was soll dieser Bot bei jedem Lauf tun?",
        "Que doit faire ce Bot à chaque exécution ?",
        "¿Qué debe hacer este Bot en cada ejecución?",
        "O que este Bot deve fazer em cada execução?",
        "Что этот Bot должен делать при каждом запуске?"
    ),
    row!(
        "Working",
        "作業中",
        "작업 중",
        "Arbeitet",
        "En cours",
        "Trabajando",
        "Trabalhando",
        "Работает"
    ),
    row!(
        "Working…",
        "処理中…",
        "처리 중…",
        "Arbeitet…",
        "En cours…",
        "Trabajando…",
        "Trabalhando…",
        "Работает…"
    ),
    row!(
        "Write Markdown notes here…",
        "ここに Markdown ノートを入力…",
        "여기에 Markdown 노트를 작성하세요…",
        "Markdown-Notizen hier schreiben…",
        "Rédigez des notes Markdown ici…",
        "Escribe notas en Markdown aquí…",
        "Escreva notas em Markdown aqui…",
        "Пишите заметки в Markdown здесь…"
    ),
    row!("You", "あなた", "나", "Du", "Vous", "Tú", "Você", "Вы"),
    // Format templates (resolved via BotSpaceLocale::tr_fmt)
    row!(
        "Replying to {sender}",
        "{sender} への返信",
        "{sender}님에게 답장",
        "Antwort an {sender}",
        "Réponse à {sender}",
        "Respondiendo a {sender}",
        "Respondendo a {sender}",
        "Ответ {sender}"
    ),
    row!(
        "Message {name}…",
        "{name} にメッセージを送信…",
        "{name}에게 메시지 보내기…",
        "Nachricht an {name}…",
        "Message à {name}…",
        "Mensaje a {name}…",
        "Mensagem para {name}…",
        "Сообщение для {name}…"
    ),
    row!(
        "{count} bots · {working} working",
        "{count} 体の Bot · {working} 体が処理中",
        "Bot {count}개 · {working}개 작업 중",
        "{count} Bots · {working} aktiv",
        "{count} Bots · {working} en cours",
        "{count} Bots · {working} trabajando",
        "{count} Bots · {working} trabalhando",
        "{count} Bot · {working} в работе"
    ),
    row!(
        "{count} bots",
        "{count} 体の Bot",
        "Bot {count}개",
        "{count} Bots",
        "{count} Bots",
        "{count} Bots",
        "{count} Bots",
        "{count} Bot"
    ),
    row!(
        "{count} bots in group",
        "グループ内の Bot {count} 体",
        "그룹 내 Bot {count}개",
        "{count} Bots in der Gruppe",
        "{count} Bots dans le groupe",
        "{count} Bots en el grupo",
        "{count} Bots no grupo",
        "{count} Bot в группе"
    ),
    row!(
        "Needs you · {title}",
        "確認待ち · {title}",
        "확인 필요 · {title}",
        "Braucht dich · {title}",
        "Action requise · {title}",
        "Te necesita · {title}",
        "Precisa de você · {title}",
        "Требует внимания · {title}"
    ),
    row!(
        "{count} idle bots — Review",
        "休眠中の Bot {count} 体 · 確認",
        "유휴 Bot {count}개 · 정리",
        "{count} inaktive Bots — Prüfen",
        "{count} Bots inactifs — Vérifier",
        "{count} Bots inactivos — Revisar",
        "{count} Bots ociosos — Revisar",
        "{count} неактивных Bot — Проверить"
    ),
    row!(
        "Projects · {count}",
        "プロジェクト · {count} 件",
        "프로젝트 · {count}개",
        "Projekte · {count}",
        "Projets · {count}",
        "Proyectos · {count}",
        "Projetos · {count}",
        "Проекты · {count}"
    ),
    row!(
        "Adopt {name}",
        "{name} を迎える",
        "{name} 입양하기",
        "{name} adoptieren",
        "Adopter {name}",
        "Adoptar a {name}",
        "Adotar {name}",
        "Выбрать {name}"
    ),
    row!(
        "{days}d idle",
        "{days} 日間休眠",
        "{days}일 유휴",
        "{days} T. inaktiv",
        "Inactif depuis {days} j",
        "{days} d inactivo",
        "{days} d ocioso",
        "Неактивен {days} дн."
    ),
    row!(
        "Creating {name}...",
        "{name} を作成中...",
        "{name} 생성 중...",
        "{name} wird erstellt...",
        "Création de {name}...",
        "Creando {name}...",
        "Criando {name}...",
        "Создание {name}..."
    ),
    row!(
        "Every {hours}h",
        "{hours}時間ごと",
        "{hours}시간마다",
        "Alle {hours} Std.",
        "Toutes les {hours}h",
        "Cada {hours} h",
        "A cada {hours}h",
        "Каждые {hours} ч"
    ),
    row!(
        "Every {minutes}m",
        "{minutes}分ごと",
        "{minutes}분마다",
        "Alle {minutes} Min.",
        "Toutes les {minutes} min",
        "Cada {minutes} min",
        "A cada {minutes} min",
        "Каждые {minutes} мин"
    ),
    row!(
        "Daily {time}",
        "毎日 {time}",
        "매일 {time}",
        "Täglich {time}",
        "Quotidien {time}",
        "Diario {time}",
        "Diário {time}",
        "Ежедневно {time}"
    ),
    row!(
        "Created bot {name}",
        "Bot {name} を作成しました",
        "Bot {name} 생성됨",
        "Bot {name} erstellt",
        "Bot {name} créé",
        "Bot {name} creado",
        "Bot {name} criado",
        "Создан Bot {name}"
    ),
    row!(
        "Messaged {name}",
        "{name} にメッセージを送信しました",
        "{name}에게 메시지를 보냈습니다",
        "Nachricht an {name} gesendet",
        "Message envoyé à {name}",
        "Mensaje enviado a {name}",
        "Mensagem enviada para {name}",
        "Отправлено сообщение {name}"
    ),
    row!(
        "Message from {name}",
        "{name} からメッセージを受信しました",
        "{name}에게서 메시지가 도착했습니다",
        "Nachricht von {name}",
        "Message de {name}",
        "Mensaje de {name}",
        "Mensagem de {name}",
        "Сообщение от {name}"
    ),
    row!(
        "Created routine · {title}",
        "ルーチンを作成 · {title}",
        "루틴 생성됨 · {title}",
        "Routine erstellt · {title}",
        "Routine créée · {title}",
        "Rutina creada · {title}",
        "Rotina criada · {title}",
        "Создана задача · {title}"
    ),
    row!(
        "Running routine · {title}",
        "ルーチンを実行中 · {title}",
        "루틴 실행 중 · {title}",
        "Routine läuft · {title}",
        "Routine en cours · {title}",
        "Ejecutando rutina · {title}",
        "Executando rotina · {title}",
        "Выполняется задача · {title}"
    ),
    row!(
        "Updated {name}'s avatar",
        "{name} のアバターを更新しました",
        "{name}의 아바타를 업데이트했습니다",
        "Avatar von {name} aktualisiert",
        "Avatar de {name} mis à jour",
        "Avatar de {name} actualizado",
        "Avatar de {name} atualizado",
        "Аватар {name} обновлён"
    ),
    row!(
        "Bundle decode failed: {err}",
        "バンドルのデコードに失敗しました: {err}",
        "번들 디코딩 실패: {err}",
        "Bundle-Dekodierung fehlgeschlagen: {err}",
        "Échec du décodage du pack : {err}",
        "Error al decodificar el paquete: {err}",
        "Falha ao decodificar o pacote: {err}",
        "Ошибка декодирования пакета: {err}"
    ),
    row!(
        "Export write failed: {err}",
        "エクスポートの書き込みに失敗しました: {err}",
        "내보내기 저장 실패: {err}",
        "Export-Schreibfehler: {err}",
        "Échec de l'écriture de l'export : {err}",
        "Error al guardar la exportación: {err}",
        "Falha ao gravar exportação: {err}",
        "Ошибка записи экспорта: {err}"
    ),
    row!(
        "Exported to {path} ({count} secret(s) scrubbed).",
        "{path} にエクスポートしました（{count} 件のシークレットを除去）。",
        "{path}에 내보냈습니다 (민감 정보 {count}건 제거).",
        "Nach {path} exportiert ({count} Geheimnis(se) entfernt).",
        "Exporté vers {path} ({count} secret(s) nettoyé(s)).",
        "Exportado a {path} ({count} secreto(s) ocultado(s)).",
        "Exportado para {path} ({count} segredo(s) removido(s)).",
        "Экспортировано в {path} (удалено секретов: {count})."
    ),
    row!(
        "Saved ({count} secret(s) scrubbed).",
        "保存しました（{count} 件のシークレットを除去）。",
        "저장됨 (민감 정보 {count}건 제거).",
        "Gespeichert ({count} Geheimnis(se) entfernt).",
        "Enregistré ({count} secret(s) nettoyé(s)).",
        "Guardado ({count} secreto(s) ocultado(s)).",
        "Salvo ({count} segredo(s) removido(s)).",
        "Сохранено (удалено секретов: {count})."
    ),
    // Studio avatar archetype localized names
    row!(
        "Fox Companion",
        "キツネの相棒",
        "여우 동반자",
        "Fuchs-Begleiter",
        "Compagnon Renard",
        "Compañero Zorro",
        "Companheiro Raposa",
        "Лис-помощник"
    ),
    row!(
        "Cat Companion",
        "ネコの相棒",
        "고양이 동반자",
        "Katzen-Begleiter",
        "Compagnon Chat",
        "Compañero Gato",
        "Companheiro Gato",
        "Кот-помощник"
    ),
    row!(
        "Owl Sage",
        "フクロウの賢者",
        "부엉이 현자",
        "Eulen-Weiser",
        "Hibou Sage",
        "Búho Sabio",
        "Coruja Sábia",
        "Мудрая Сова"
    ),
    row!(
        "Bear Guardian",
        "クマの守護者",
        "곰 수호자",
        "Bären-Wächter",
        "Ours Gardien",
        "Oso Guardián",
        "Urso Guardião",
        "Медведь-хранитель"
    ),
    row!(
        "Otter Explorer",
        "カワウソの探検家",
        "수달 탐험가",
        "Otter-Entdecker",
        "Loutre Exploratrice",
        "Nutria Exploradora",
        "Lontra Exploradora",
        "Выдра-исследователь"
    ),
    row!(
        "Robot Core",
        "ロボットコア",
        "로봇 코어",
        "Roboter-Kern",
        "Cœur Robot",
        "Núcleo Robot",
        "Núcleo Robô",
        "Робот-ядро"
    ),
    row!(
        "Mochi Spirit",
        "もち精霊",
        "모찌 정령",
        "Mochi-Geist",
        "Esprit Mochi",
        "Espíritu Mochi",
        "Espírito Mochi",
        "Дух Моти"
    ),
    row!(
        "Crystal Prism",
        "クリスタルプリズム",
        "크리스털 프리즘",
        "Kristall-Prisma",
        "Prisme de cristal",
        "Prisma de cristal",
        "Prisma de cristal",
        "Кристальная призма"
    ),
    row!(
        "Cloud Puff",
        "クラウドパフ",
        "구름 요정",
        "Wolkenflocke",
        "Nuage doux",
        "Nube suave",
        "Nuvem macia",
        "Облачко"
    ),
    row!(
        "Mecha Droid",
        "メカドロイド",
        "메카 드로이드",
        "Mecha-Droide",
        "Droïde Méca",
        "Droide Meca",
        "Droide Meca",
        "Меха-дроид"
    ),
    row!(
        "Star Sprite",
        "スタースプライト",
        "별빛 정령",
        "Sternengeist",
        "Lutin Stellaire",
        "Duende Estelar",
        "Espírito Estelar",
        "Звёздный дух"
    ),
    row!(
        "Pebble Buddy",
        "ペブルバディ",
        "조약돌 친구",
        "Kiesel-Freund",
        "Ami Galet",
        "Amigo Guijarro",
        "Amigo Pedrinha",
        "Друг-камешек"
    ),
    // 3D silhouette gallery preset labels
    row!(
        "Orb",
        "オーブ",
        "오브",
        "Kugel",
        "Orbe",
        "Orbe",
        "Orbe",
        "Сфера"
    ),
    row!(
        "Capsule",
        "カプセル",
        "캡슐",
        "Kapsel",
        "Capsule",
        "Cápsula",
        "Cápsula",
        "Капсула"
    ),
    row!(
        "Kitty",
        "キティ",
        "키티",
        "Kätzchen",
        "Chaton",
        "Gatito",
        "Gatinho",
        "Котёнок"
    ),
    row!(
        "Puppy",
        "パピー",
        "퍼피",
        "Welpe",
        "Chiot",
        "Cachorro",
        "Filhote",
        "Щенок"
    ),
    row!(
        "Cloud",
        "クラウド",
        "구름",
        "Wolke",
        "Nuage",
        "Nube",
        "Nuvem",
        "Облако"
    ),
    row!(
        "Sprout",
        "スプラウト",
        "새싹",
        "Spross",
        "Pousse",
        "Brote",
        "Broto",
        "Росток"
    ),
    row!(
        "Star",
        "スター",
        "별",
        "Stern",
        "Étoile",
        "Estrella",
        "Estrela",
        "Звезда"
    ),
    row!(
        "Cube",
        "キューブ",
        "큐브",
        "Würfel",
        "Cube",
        "Cubo",
        "Cubo",
        "Куб"
    ),
    row!(
        "Heart",
        "ハート",
        "하트",
        "Herz",
        "Cœur",
        "Corazón",
        "Coração",
        "Сердце"
    ),
    row!(
        "Sprite",
        "スプライト",
        "스프라이트",
        "Kobold",
        "Lutin",
        "Duende",
        "Duende",
        "Дух"
    ),
    row!(
        "Drop",
        "ドロップ",
        "물방울",
        "Tropfen",
        "Goutte",
        "Gota",
        "Gota",
        "Капля"
    ),
    row!(
        "Clover",
        "クローバー",
        "클로버",
        "Klee",
        "Trèfle",
        "Trébol",
        "Trevo",
        "Клевер"
    ),
    row!(
        "Crown",
        "クラウン",
        "왕관",
        "Krone",
        "Couronne",
        "Corona",
        "Coroa",
        "Корона"
    ),
    row!(
        "Mug",
        "マグ",
        "머그",
        "Becher",
        "Tasse",
        "Taza",
        "Caneca",
        "Кружка"
    ),
    row!(
        "Crystal",
        "クリスタル",
        "크리스털",
        "Kristall",
        "Cristal",
        "Cristal",
        "Cristal",
        "Кристалл"
    ),
    row!(
        "Black",
        "ブラック",
        "블랙",
        "Schwarz",
        "Noir",
        "Negro",
        "Preto",
        "Чёрный"
    ),
    row!(
        "White",
        "ホワイト",
        "화이트",
        "Weiß",
        "Blanc",
        "Blanco",
        "Branco",
        "Белый"
    ),
    row!(
        "Chatty Bursts",
        "短文連投",
        "짧은 연속 말풍선",
        "Kurze Chat-Folgen",
        "Messages en rafale",
        "Mensajes seguidos",
        "Mensagens seguidas",
        "Короткие подряд"
    ),
    row!(
        "Smart Default",
        "スマート標準",
        "스마트 기본",
        "Smart-Standard",
        "Défaut intelligent",
        "Predeterminado inteligente",
        "Padrão inteligente",
        "Умный по умолчанию"
    ),
    row!(
        "All Members",
        "全員参加",
        "모든 멤버",
        "Alle Mitglieder",
        "Tous les membres",
        "Todos los miembros",
        "Todos os membros",
        "Все участники"
    ),
    row!(
        "Mentions Only",
        "@メンションのみ",
        "@멘션만",
        "Nur @Erwähnungen",
        "Mentions uniquement",
        "Solo @menciones",
        "Somente @menções",
        "Только @упоминания"
    ),
    row!(
        "Reply Mode",
        "返信モード",
        "응답 모드",
        "Antwortmodus",
        "Mode de réponse",
        "Modo de respuesta",
        "Modo de resposta",
        "Режим ответов"
    ),
    row!(
        "Replies default to the active Bot unless @mentioned. Bots can @Name teammates to hand off.",
        "@メンションがない場合は現在の担当 Bot が返信します。Bot 同士は @名前 で自動リレーできます。",
        "@멘션이 없으면 현재 활성 Bot이 응답합니다. Bot은 @이름으로 다음 차례를 자동 인계할 수 있습니다.",
        "Ohne @Erwähnung antwortet der aktive Bot. Bots können per @Name automatisch übergeben.",
        "Sans @mention, le Bot actif répond par défaut. Les Bots peuvent passer le relais via @Nom.",
        "Sin @mención responde el Bot activo. Los Bots pueden pasar el turno mencionando @Nombre.",
        "Sem @menção, o Bot ativo responde. Os Bots podem passar a vez mencionando @Nome.",
        "Без @упоминания отвечает активный Bot. Боты могут передавать ход через @Имя."
    ),
    row!(
        "Unaddressed messages notify all members; Bots with nothing to add stay quiet automatically.",
        "宛先指定のないメッセージは全員に届き、発言不要な Bot は自動で静かに待機します。",
        "지정 없는 메시지는 모든 멤버에게 전달되며, 할 말이 없는 Bot은 자동으로 조용히 유지됩니다.",
        "Nachrichten ohne @Erwähnung gehen an alle; Bots ohne Beitrag bleiben automatisch still.",
        "Les messages sans mention notifient tous les membres ; les Bots sans ajout restent silencieux.",
        "Los mensajes sin mención llegan a todos; los Bots sin nada que aportar permanecen en silencio.",
        "Mensagens sem menção avisam todos; Bots sem nada a acrescentar permanecem em silêncio.",
        "Сообщения без @упоминания видят все; боты, которым нечего добавить, автоматически молчат."
    ),
    row!(
        "Only explicit @Bot or @everyone mentions wake members; unaddressed messages stay quiet.",
        "明示的な @Bot または @everyone のみ反応し、メンションのないメッセージには応答しません。",
        "명시적인 @Bot 또는 @everyone 멘션에만 응답하며, 멘션 없는 메시지는 조용히 유지됩니다.",
        "Nur explizite @Bot- oder @everyone-Erwähnungen wecken Mitglieder; anderes bleibt still.",
        "Seules les mentions @Bot ou @everyone réveillent les membres ; les autres messages restent silencieux.",
        "Solo las menciones @Bot o @everyone activan a los miembros; el resto permanece en silencio.",
        "Apenas menções @Bot ou @everyone acordam os membros; o restante fica silencioso.",
        "Отвечают только при явном @Bot или @everyone; сообщения без упоминаний остаются без ответа."
    ),
    row!(
        "Replying: All members · quiet enabled",
        "返信対象：全員 · 自動サイレント有効",
        "응답 대상: 전체 멤버 · 자동 정숙 켜짐",
        "Antwortet: Alle Mitglieder · Stummmodus aktiv",
        "Réponse : Tous les membres · mode discret actif",
        "Responde: Todos los miembros · silencio automático",
        "Respondendo: Todos os membros · silêncio ativo",
        "Ответят: Все участники · тихий режим"
    ),
    row!(
        "Replying: All members",
        "返信対象：全員",
        "응답 대상: 전체 멤버",
        "Antwortet: Alle Mitglieder",
        "Réponse : Tous les membres",
        "Responde: Todos los miembros",
        "Respondendo: Todos os membros",
        "Ответят: Все участники"
    ),
    row!(
        "Replying: ",
        "返信対象：",
        "응답 대상: ",
        "Antwortet: ",
        "Réponse : ",
        "Responde: ",
        "Respondendo: ",
        "Ответит: "
    ),
    row!(
        "Mentions only · @mention a Bot to wake",
        "@メンション限定 · @名前 で Bot を呼び出し",
        "@멘션 전용 · @이름으로 Bot 호출",
        "Nur @Erwähnungen · @Name zum Wecken",
        "Mentions uniquement · @Nom pour réveiller",
        "Solo @menciones · escribe @Nombre para activar",
        "Somente @menções · use @Nome para chamar",
        "Только @упоминания · напишите @Имя для ответа"
    ),
    row!(
        "Reply",
        "返信",
        "답장",
        "Antworten",
        "Répondre",
        "Responder",
        "Responder",
        "Ответить"
    ),
    row!(
        "Copy selection",
        "選択部分をコピー",
        "선택 영역 복사",
        "Auswahl kopieren",
        "Copier la sélection",
        "Copiar selección",
        "Copiar seleção",
        "Копировать выделенное"
    ),
    row!(
        "Copy message",
        "メッセージ全文をコピー",
        "메시지 전체 복사",
        "Nachricht kopieren",
        "Copier le message",
        "Copiar mensaje",
        "Copiar mensagem",
        "Копировать сообщение"
    ),
    row!(
        "Select all",
        "すべて選択",
        "모두 선택",
        "Alles auswählen",
        "Tout sélectionner",
        "Seleccionar todo",
        "Selecionar tudo",
        "Выделить всё"
    ),
    row!(
        "Pick Bots to collaborate in one shared thread",
        "同じスレッドで協力する Bot を選択してください",
        "함께 협업할 Bot을 선택하세요",
        "Wähle Bots für einen gemeinsamen Thread aus",
        "Choisissez les Bots pour collaborer dans un fil commun",
        "Elige Bots para colaborar en un hilo compartido",
        "Escolha Bots para colaborar em uma conversa compartilhada",
        "Выберите Bot для совместной работы в одном чате"
    ),
    row!(
        "1 Bot selected · Add more or create right away",
        "1 体の Bot を選択中 · 追加またはこのまま作成できます",
        "Bot 1개 선택됨 · 더 추가하거나 바로 만들 수 있습니다",
        "1 Bot ausgewählt · Weitere hinzufügen oder direkt erstellen",
        "1 Bot sélectionné · Ajoutez-en d'autres ou créez dès maintenant",
        "1 Bot seleccionado · Añade más o créalo ahora",
        "1 Bot selecionado · Adicione mais ou crie agora",
        "Выбран 1 Bot · Добавьте ещё или создайте сразу"
    ),
    row!(
        "{count} Bots selected · First selected leads by default",
        "{count} 体の Bot を選択中 · 最初に選んだ Bot がデフォルトで返信します",
        "Bot {count}개 선택됨 · 첫 번째 Bot이 기본 응답을 맡습니다",
        "{count} Bots ausgewählt · Der erste antwortet standardmäßig",
        "{count} Bots sélectionnés · Le premier répond par défaut",
        "{count} Bots seleccionados · El primero responde por defecto",
        "{count} Bots selecionados · O primeiro responde por padrão",
        "Выбрано Bot: {count} · Первый отвечает по умолчанию"
    ),
    row!(
        "Group name (optional)",
        "グループ名（任意）",
        "그룹 이름 (선택)",
        "Gruppenname (optional)",
        "Nom du groupe (facultatif)",
        "Nombre del grupo (opcional)",
        "Nome do grupo (opcional)",
        "Название группы (необязательно)"
    ),
    row!(
        "All Bots",
        "全 Bot が返信",
        "모든 Bot",
        "Alle Bots",
        "Tous les Bots",
        "Todos los Bots",
        "Todos os Bots",
        "Все Bot"
    ),
    row!(
        "@Mentions only",
        "@メンション時のみ",
        "@멘션 시에만",
        "Nur bei @Erwähnung",
        "@Mentions uniquement",
        "Solo @menciones",
        "Somente @menções",
        "Только @упоминания"
    ),
    row!(
        "Default Bot replies unless you @mention another Bot.",
        "別の Bot を @メンションしない限り、デフォルトの Bot が返信します。",
        "다른 Bot을 @멘션하지 않으면 기본 Bot이 응답합니다.",
        "Der Standard-Bot antwortet, sofern du keinen anderen Bot @erwähnst.",
        "Le Bot principal répond sauf si vous @mentionnez un autre Bot.",
        "El Bot principal responde salvo que @menciones a otro Bot.",
        "O Bot principal responde, a menos que você @mencione outro Bot.",
        "По умолчанию отвечает ведущий Bot, если не @упомянут другой."
    ),
    row!(
        "All selected Bots reply together on every message.",
        "メッセージごとに選択したすべての Bot が一斉に返信します。",
        "모든 메시지에 선택된 모든 Bot이 함께 응답합니다.",
        "Alle ausgewählten Bots antworten gemeinsam auf jede Nachricht.",
        "Tous les Bots sélectionnés répondent ensemble à chaque message.",
        "Todos los Bots seleccionados responden juntos a cada mensaje.",
        "Todos os Bots selecionados respondem juntos a cada mensagem.",
        "На каждое сообщение отвечают все выбранные Bot."
    ),
    row!(
        "Bots stay quiet until explicitly @mentioned.",
        "明示的に @メンションされるまで Bot は静かに待機します。",
        "명시적으로 @멘션될 때까지 Bot은 조용히 대기합니다.",
        "Bots bleiben still, bis sie ausdrücklich @erwähnt werden.",
        "Les Bots restent silencieux jusqu'à être explicitement @mentionnés.",
        "Los Bots permanecen en silencio hasta ser @mencionados explícitamente.",
        "Os Bots ficam em silêncio até serem @mencionados explicitamente.",
        "Bot молчат, пока их явно не @упомянут."
    ),
    row!(
        "No matching Bots",
        "一致する Bot がありません",
        "일치하는 Bot이 없습니다",
        "Keine passenden Bots",
        "Aucun Bot correspondant",
        "No hay Bots coincidentes",
        "Nenhum Bot correspondente",
        "Подходящих Bot не найдено"
    ),
    row!(
        "Create Group ({count})",
        "グループを作成 ({count})",
        "그룹 만들기 ({count})",
        "Gruppe erstellen ({count})",
        "Créer le groupe ({count})",
        "Crear grupo ({count})",
        "Criar grupo ({count})",
        "Создать группу ({count})"
    ),
    row!(
        "Bot name…",
        "Bot 名…",
        "Bot 이름…",
        "Bot-Name…",
        "Nom du Bot…",
        "Nombre del Bot…",
        "Nome do Bot…",
        "Имя Bot…"
    ),
    row!(
        "Group name…",
        "グループ名…",
        "그룹 이름…",
        "Gruppenname…",
        "Nom du groupe…",
        "Nombre del grupo…",
        "Nome do grupo…",
        "Название группы…"
    ),
    row!(
        "Rename Bot",
        "Bot 名を変更",
        "Bot 이름 변경",
        "Bot umbenennen",
        "Renommer le Bot",
        "Renombrar Bot",
        "Renomear Bot",
        "Переименовать Bot"
    ),
    row!(
        "Rename Group",
        "グループ名を変更",
        "그룹 이름 변경",
        "Gruppe umbenennen",
        "Renommer le groupe",
        "Renombrar grupo",
        "Renomear grupo",
        "Переименовать группу"
    ),
    row!(
        "Create group",
        "グループを作成",
        "그룹 만들기",
        "Gruppe erstellen",
        "Créer un groupe",
        "Crear grupo",
        "Criar grupo",
        "Создать группу"
    ),
    row!(
        "New group chat",
        "新しいグループチャット",
        "새 그룹 채팅",
        "Neuer Gruppenchat",
        "Nouveau groupe de discussion",
        "Nuevo chat grupal",
        "Novo chat em grupo",
        "Новый групповой чат"
    ),
    row!(
        "History",
        "履歴",
        "기록",
        "Verlauf",
        "Historique",
        "Historial",
        "Histórico",
        "История"
    ),
    row!(
        "Chat History",
        "チャット履歴",
        "채팅 기록",
        "Chatverlauf",
        "Historique des discussions",
        "Historial de chats",
        "Histórico de conversas",
        "История чатов"
    ),
    row!(
        "No chat history yet.",
        "チャット履歴はまだありません。",
        "아직 채팅 기록이 없습니다.",
        "Noch kein Chatverlauf vorhanden.",
        "Aucun historique de discussion pour le moment.",
        "Aún no hay historial de chats.",
        "Ainda não há histórico de conversas.",
        "Истории чатов пока нет."
    ),
    row!(
        "Current",
        "現在",
        "현재",
        "Aktuell",
        "Actuel",
        "Actual",
        "Atual",
        "Текущий"
    ),
    row!(
        "Show less",
        "折りたたむ",
        "접기",
        "Weniger anzeigen",
        "Afficher moins",
        "Mostrar menos",
        "Mostrar menos",
        "Свернуть"
    ),
    row!(
        "Show all ({count})",
        "すべて表示（{count}）",
        "모두 보기 ({count})",
        "Alle anzeigen ({count})",
        "Tout afficher ({count})",
        "Mostrar todo ({count})",
        "Mostrar tudo ({count})",
        "Показать все ({count})"
    ),
    row!(
        "Yesterday {time}",
        "昨日 {time}",
        "어제 {time}",
        "Gestern {time}",
        "Hier {time}",
        "Ayer {time}",
        "Ontem {time}",
        "Вчера {time}"
    ),
    row!(
        "No messages",
        "メッセージなし",
        "메시지 없음",
        "Keine Nachrichten",
        "Aucun message",
        "Sin mensajes",
        "Sem mensagens",
        "Нет сообщений"
    ),
    row!(
        "1 message",
        "1件のメッセージ",
        "메시지 1개",
        "1 Nachricht",
        "1 message",
        "1 mensaje",
        "1 mensagem",
        "1 сообщение"
    ),
    row!(
        "{count} messages",
        "{count}件のメッセージ",
        "메시지 {count}개",
        "{count} Nachrichten",
        "{count} messages",
        "{count} mensajes",
        "{count} mensagens",
        "Сообщений: {count}"
    ),
    row!(
        "Empty chat",
        "空のチャット",
        "빈 채팅",
        "Leerer Chat",
        "Discussion vide",
        "Chat vacío",
        "Conversa vazia",
        "Пустой чат"
    ),
    row!(
        "Previous chat",
        "以前のチャット",
        "이전 채팅",
        "Vorheriger Chat",
        "Discussion précédente",
        "Chat anterior",
        "Conversa anterior",
        "Предыдущий чат"
    ),
    row!(
        "Started a fresh chat · Previous chat ({count} messages) is still saved.",
        "新しいチャットを開始しました・以前のチャット（{count}件）は保存されています。",
        "새 채팅을 시작했습니다 · 이전 채팅(메시지 {count}개)은 그대로 보관됩니다.",
        "Neuer Chat gestartet · Der vorherige Chat ({count} Nachrichten) bleibt gespeichert.",
        "Nouvelle discussion démarrée · La discussion précédente ({count} messages) est conservée.",
        "Nuevo chat iniciado · El chat anterior ({count} mensajes) sigue guardado.",
        "Nova conversa iniciada · A conversa anterior ({count} mensagens) continua salva.",
        "Начат новый чат · Предыдущий чат (сообщений: {count}) сохранён."
    ),
    row!(
        "Started a fresh chat · Your previous chat is still saved.",
        "新しいチャットを開始しました・以前のチャットは保存されています。",
        "새 채팅을 시작했습니다 · 이전 채팅은 그대로 보관됩니다.",
        "Neuer Chat gestartet · Dein vorheriger Chat bleibt gespeichert.",
        "Nouvelle discussion démarrée · Votre discussion précédente est conservée.",
        "Nuevo chat iniciado · Tu chat anterior sigue guardado.",
        "Nova conversa iniciada · Sua conversa anterior continua salva.",
        "Начат новый чат · Предыдущий чат сохранён."
    ),
    row!(
        "Undo · Back to previous",
        "元に戻す・前のチャットへ",
        "실행 취소 · 이전 채팅으로",
        "Rückgängig · Zum vorherigen Chat",
        "Annuler · Revenir à la précédente",
        "Deshacer · Volver al anterior",
        "Desfazer · Voltar à anterior",
        "Отменить · Вернуться к прошлому"
    ),
    row!(
        "Follow-ups",
        "フォローアップ",
        "후속 항목",
        "Nachverfolgungen",
        "Suivis",
        "Seguimientos",
        "Acompanhamentos",
        "На контроле"
    ),
    row!(
        "Pending watches",
        "待機中の監視",
        "대기 중인 감시",
        "Ausstehende Überwachungen",
        "Veilles en attente",
        "Vigilancias pendientes",
        "Monitoramentos pendentes",
        "Ожидающие проверки"
    ),
    row!(
        "Due now",
        "まもなく実行",
        "곧 실행",
        "Jetzt fällig",
        "Imminent",
        "Vence ahora",
        "Vence agora",
        "Скоро сработает"
    ),
    row!(
        "In <1m",
        "1分以内",
        "1분 이내",
        "In <1 Min.",
        "Dans <1 min",
        "En <1 min",
        "Em <1 min",
        "Менее чем через 1 мин"
    ),
    row!(
        "In {minutes}m · {time}",
        "{minutes}分後 · {time}",
        "{minutes}분 후 · {time}",
        "In {minutes} Min. · {time}",
        "Dans {minutes} min · {time}",
        "En {minutes} min · {time}",
        "Em {minutes} min · {time}",
        "Через {minutes} мин · {time}"
    ),
    row!(
        "In {hours}h · {time}",
        "{hours}時間後 · {time}",
        "{hours}시간 후 · {time}",
        "In {hours} Std. · {time}",
        "Dans {hours} h · {time}",
        "En {hours} h · {time}",
        "Em {hours} h · {time}",
        "Через {hours} ч · {time}"
    ),
    row!(
        "In {hours}h {minutes}m · {time}",
        "{hours}時間{minutes}分後 · {time}",
        "{hours}시간 {minutes}분 후 · {time}",
        "In {hours} Std. {minutes} Min. · {time}",
        "Dans {hours} h {minutes} min · {time}",
        "En {hours} h {minutes} min · {time}",
        "Em {hours} h {minutes} min · {time}",
        "Через {hours} ч {minutes} мин · {time}"
    ),
    row!(
        "Tomorrow {time}",
        "明日 {time}",
        "내일 {time}",
        "Morgen {time}",
        "Demain {time}",
        "Mañana {time}",
        "Amanhã {time}",
        "Завтра {time}"
    ),
    row!(
        "Topic",
        "トピック",
        "토픽",
        "Thema",
        "Sujet",
        "Tema",
        "Tópico",
        "Тема"
    ),
    row!(
        "Access",
        "アクセスと機器",
        "기기 및 권한",
        "Zugriff",
        "Accès",
        "Acceso",
        "Acesso",
        "Доступ"
    ),
    row!(
        "Access & devices",
        "アクセスとデバイス",
        "기기 및 권한",
        "Zugriff & Geräte",
        "Accès et appareils",
        "Acceso y dispositivos",
        "Acesso e dispositivos",
        "Доступ и устройства"
    ),
    row!(
        "Active · {count} routines",
        "稼働中 · {count} 件のルーチン",
        "활성 · 루틴 {count}개",
        "Aktiv · {count} Routinen",
        "Actif · {count} routines",
        "Activo · {count} rutinas",
        "Ativo · {count} rotinas",
        "Активен · {count} задач"
    ),
    row!(
        "Activity",
        "アクティビティ",
        "활동",
        "Aktivität",
        "Activité",
        "Actividad",
        "Atividade",
        "Активность"
    ),
    row!(
        "Agent & Identity",
        "エージェントとプロフィール",
        "에이전트 및 프로필",
        "Agent & Identität",
        "Agent et identité",
        "Agente e identidad",
        "Agente e identidade",
        "Агент и профиль"
    ),
    row!(
        "All clear",
        "すべて完了",
        "대기 작업 없음",
        "Alles erledigt",
        "Tout est à jour",
        "Todo al día",
        "Tudo em dia",
        "Всё спокойно"
    ),
    row!(
        "Appearance",
        "外観",
        "외형",
        "Erscheinungsbild",
        "Apparence",
        "Apariencia",
        "Aparência",
        "Внешний вид"
    ),
    row!(
        "Ask or hand off a task",
        "質問またはタスクを引き継ぐ",
        "질문하거나 작업 인계",
        "Fragen oder Aufgabe übergeben",
        "Demander ou confier une tâche",
        "Consultar o delegar una tarea",
        "Consultar ou delegar tarefa",
        "Спросить или передать задачу"
    ),
    row!(
        "Automation",
        "自動化",
        "자동화",
        "Automatisierung",
        "Automatisation",
        "Automatización",
        "Automação",
        "Автоматизация"
    ),
    row!(
        "Automation & Memory",
        "自動化とメモリ",
        "자동화 및 메모리",
        "Automatisierung & Speicher",
        "Automatisation et mémoire",
        "Automatización y memoria",
        "Automação e memória",
        "Автоматизация и память"
    ),
    row!(
        "Behavior",
        "振る舞い",
        "동작 방식",
        "Verhalten",
        "Comportement",
        "Comportamiento",
        "Comportamento",
        "Поведение"
    ),
    row!(
        "Bot settings",
        "Bot 設定",
        "Bot 설정",
        "Bot-Einstellungen",
        "Paramètres du Bot",
        "Ajustes del Bot",
        "Configurações do Bot",
        "Настройки Bot"
    ),
    row!(
        "Click the model row above to switch Agent, Provider, or reasoning effort.",
        "上のモデル行をクリックして、エージェント・プロバイダー・推論強度を切り替えます。",
        "위의 모델 행을 클릭해 에이전트, 프로바이더 또는 추론 강도를 전환하세요.",
        "Klicke oben auf die Modellzeile, um Agent, Anbieter oder Denkaufwand zu wechseln.",
        "Cliquez sur la ligne de modèle ci-dessus pour changer d'agent, de fournisseur ou d'effort de raisonnement.",
        "Haz clic en la fila del modelo arriba para cambiar de agente, proveedor o esfuerzo de razonamiento.",
        "Clique na linha de modelo acima para trocar de agente, provedor ou esforço de raciocínio.",
        "Нажмите на строку модели выше, чтобы сменить агента, провайдера или глубину рассуждений."
    ),
    row!(
        "Copy workspace path",
        "ワークスペースのパスをコピー",
        "워크스페이스 경로 복사",
        "Workspace-Pfad kopieren",
        "Copier le chemin de l'espace de travail",
        "Copiar ruta del espacio de trabajo",
        "Copiar caminho do workspace",
        "Копировать путь рабочей области"
    ),
    row!(
        "Edit SOUL.md",
        "SOUL.md を編集",
        "SOUL.md 편집",
        "SOUL.md bearbeiten",
        "Modifier SOUL.md",
        "Editar SOUL.md",
        "Editar SOUL.md",
        "Редактировать SOUL.md"
    ),
    row!(
        "Enable Look Around",
        "巡回チェックを有効化",
        "자동 둘러보기 활성화",
        "Umschauen aktivieren",
        "Activer la veille proactive",
        "Activar supervisión activa",
        "Ativar inspeção automática",
        "Включить автообзор"
    ),
    row!(
        "Enter keyword to forget",
        "忘却するキーワードを入力",
        "잊을 키워드를 입력하세요",
        "Stichwort zum Vergessen eingeben",
        "Saisir un mot-clé à oublier",
        "Introduce una palabra clave a olvidar",
        "Digite a palavra-chave para esquecer",
        "Введите ключевое слово для удаления"
    ),
    row!(
        "Forget Keyword",
        "キーワードを忘却",
        "키워드 잊기",
        "Stichwort vergessen",
        "Oublier un mot-clé",
        "Olvidar palabra clave",
        "Esquecer palavra-chave",
        "Забыть ключевое слово"
    ),
    row!(
        "Group Assignment",
        "グループ割り当て",
        "그룹 지정",
        "Gruppenzuweisung",
        "Attribution de groupe",
        "Asignación de grupo",
        "Atribuição de grupo",
        "Назначение группы"
    ),
    row!(
        "Host Readiness",
        "ホスト準備状況",
        "호스트 준비 상태",
        "Host-Bereitschaft",
        "État de l'hôte",
        "Disponibilidad del host",
        "Prontidão do host",
        "Готовность хоста"
    ),
    row!(
        "Inspect MEMORY.md, SOUL.md, notes & files",
        "MEMORY.md・SOUL.md・ノート・ファイルを確認",
        "MEMORY.md, SOUL.md, 노트 및 파일 확인",
        "MEMORY.md, SOUL.md, Notizen & Dateien prüfen",
        "Consulter MEMORY.md, SOUL.md, notes et fichiers",
        "Ver MEMORY.md, SOUL.md, notas y archivos",
        "Ver MEMORY.md, SOUL.md, notas e arquivos",
        "Просмотр MEMORY.md, SOUL.md, заметок и файлов"
    ),
    row!(
        "Look Around & Routines",
        "巡回チェックとルーチン",
        "자동 둘러보기 및 루틴",
        "Umschauen & Routinen",
        "Veille et routines",
        "Supervisión y rutinas",
        "Inspeção e rotinas",
        "Автообзор и задачи"
    ),
    row!(
        "Look Around on",
        "巡回チェック有効",
        "자동 둘러보기 켜짐",
        "Umschauen an",
        "Veille active",
        "Supervisión activa",
        "Inspeção ativa",
        "Автообзор вкл."
    ),
    row!(
        "Manage",
        "管理",
        "관리",
        "Verwalten",
        "Gérer",
        "Gestionar",
        "Gerenciar",
        "Управление"
    ),
    row!(
        "Manage project access, SayGo & device stages",
        "プロジェクト権限・SayGo・デバイスステージを管理",
        "프로젝트 권한, SayGo 및 기기 스테이지 관리",
        "Projektzugriff, SayGo & Gerätestages verwalten",
        "Gérer l'accès aux projets, SayGo et les scènes d'appareils",
        "Gestionar acceso a proyectos, SayGo y vistas de dispositivos",
        "Gerenciar acesso a projetos, SayGo e palcos de dispositivos",
        "Управление доступом к проектам, SayGo и устройствами"
    ),
    row!(
        "Memory & Persona",
        "メモリとペルソナ",
        "메모리 및 페르소나",
        "Speicher & Persona",
        "Mémoire et persona",
        "Memoria y personalidad",
        "Memória e persona",
        "Память и личность"
    ),
    row!(
        "Memory & library",
        "メモリとライブラリ",
        "메모리 및 라이브러리",
        "Speicher & Bibliothek",
        "Mémoire et bibliothèque",
        "Memoria y biblioteca",
        "Memória e biblioteca",
        "Память и библиотека"
    ),
    row!(
        "Memory Maintenance",
        "メモリメンテナンス",
        "메모리 유지 관리",
        "Speicherwartung",
        "Maintenance mémoire",
        "Mantenimiento de memoria",
        "Manutenção de memória",
        "Обслуживание памяти"
    ),
    row!(
        "No remote devices connected.",
        "接続中のリモートデバイスはありません。",
        "연결된 원격 기기가 없습니다.",
        "Keine entfernten Geräte verbunden.",
        "Aucun appareil distant connecté.",
        "No hay dispositivos remotos conectados.",
        "Nenhum dispositivo remoto conectado.",
        "Удалённые устройства не подключены."
    ),
    row!(
        "Pause Bot",
        "Bot を一時停止",
        "Bot 일시 중지",
        "Bot pausieren",
        "Mettre le Bot en pause",
        "Pausar Bot",
        "Pausar Bot",
        "Приостановить Bot"
    ),
    row!(
        "Permanently delete \"{name}\" and its memory?",
        "「{name}」とそのメモリを完全に削除しますか？",
        "\"{name}\" 및 모든 메모리를 영구 삭제할까요?",
        "„{name}“ und seinen Speicher dauerhaft löschen?",
        "Supprimer définitivement « {name} » et sa mémoire ?",
        "¿Eliminar permanentemente «{name}» y su memoria?",
        "Excluir permanentemente \"{name}\" e sua memória?",
        "Навсегда удалить «{name}» и его память?"
    ),
    row!(
        "Profile",
        "プロフィール",
        "프로필",
        "Profil",
        "Profil",
        "Perfil",
        "Perfil",
        "Профиль"
    ),
    row!(
        "Resume Bot",
        "Bot を再開",
        "Bot 재개",
        "Bot fortsetzen",
        "Reprendre le Bot",
        "Reanudar Bot",
        "Retomar Bot",
        "Возобновить Bot"
    ),
    row!(
        "Runtime Selection",
        "ランタイム選択",
        "런타임 선택",
        "Laufzeitauswahl",
        "Sélection du runtime",
        "Selección de entorno",
        "Seleção de runtime",
        "Выбор среды выполнения"
    ),
    row!(
        "SayGo & Links",
        "SayGo と連携",
        "SayGo 및 연동",
        "SayGo & Verknüpfungen",
        "SayGo et liaisons",
        "SayGo y enlaces",
        "SayGo e vínculos",
        "SayGo и связи"
    ),
    row!(
        "SayGo & Host",
        "SayGo とホスト",
        "SayGo 및 호스트",
        "SayGo & Host",
        "SayGo et hôte",
        "SayGo y host",
        "SayGo e host",
        "SayGo и хост"
    ),
    row!(
        "SayGo Backend",
        "SayGo バックエンド",
        "SayGo 백엔드",
        "SayGo-Backend",
        "Backend SayGo",
        "Backend de SayGo",
        "Backend SayGo",
        "Бэкенд SayGo"
    ),
    row!(
        "Scheduled Routines",
        "スケジュール済みルーチン",
        "예약된 루틴",
        "Geplante Routinen",
        "Routines planifiées",
        "Rutinas programadas",
        "Rotinas agendadas",
        "Задачи по расписанию"
    ),
    row!(
        "Settings",
        "設定",
        "설정",
        "Einstellungen",
        "Paramètres",
        "Ajustes",
        "Configurações",
        "Настройки"
    ),
    row!(
        "Sidebar Tag",
        "サイドバータグ",
        "사이드바 태그",
        "Seitenleisten-Tag",
        "Étiquette latérale",
        "Etiqueta lateral",
        "Etiqueta lateral",
        "Тег в боковой панели"
    ),
    row!(
        "Tasks, background workers, watches, and routines will appear here as this Bot works.",
        "この Bot が作業を始めると、タスク・バックグラウンドワーカー・監視・ルーチンがここに表示されます。",
        "이 Bot이 작업을 시작하면 할 일, 백그라운드 워커, 감시 및 루틴이 여기에 표시됩니다.",
        "Aufgaben, Hintergrund-Worker, Beobachtungen und Routinen erscheinen hier, sobald dieser Bot arbeitet.",
        "Les tâches, workers en arrière-plan, surveillances et routines apparaîtront ici dès que ce Bot travaille.",
        "Las tareas, workers en segundo plano, seguimientos y rutinas aparecerán aquí mientras este Bot trabaja.",
        "Tarefas, workers em segundo plano, monitoramentos e rotinas aparecerão aqui conforme este Bot trabalha.",
        "Задачи, фоновые воркеры, отслеживания и расписания появятся здесь по мере работы Bot."
    ),
    row!(
        "Tidy memory now",
        "今すぐメモリを整理",
        "지금 메모리 정리",
        "Speicher jetzt aufräumen",
        "Ranger la mémoire maintenant",
        "Ordenar memoria ahora",
        "Organizar memória agora",
        "Привести память в порядок"
    ),
    row!(
        "Voice & pointer co-pilot on this desktop",
        "このデスクトップでの音声・ポインター共同操作",
        "이 데스크톱의 음성 및 포인터 코파일럿",
        "Sprach- & Zeiger-Copilot auf diesem Desktop",
        "Copilote vocal et pointeur sur ce bureau",
        "Copiloto de voz y puntero en este escritorio",
        "Copiloto de voz e ponteiro neste desktop",
        "Голосовой и курсорный помощник на этом рабочем столе"
    ),
    row!(
        "{count} devices",
        "{count} 台のデバイス",
        "기기 {count}대",
        "{count} Geräte",
        "{count} appareils",
        "{count} dispositivos",
        "{count} dispositivos",
        "{count} устр."
    ),
    row!(
        "{count} routines",
        "{count} 件のルーチン",
        "루틴 {count}개",
        "{count} Routinen",
        "{count} routines",
        "{count} rutinas",
        "{count} rotinas",
        "{count} задач"
    ),
    row!(
        "now",
        "たった今",
        "방금",
        "gerade",
        "à l'instant",
        "ahora",
        "agora",
        "сейчас"
    ),
    row!(
        "Yesterday",
        "昨日",
        "어제",
        "Gestern",
        "Hier",
        "Ayer",
        "Ontem",
        "Вчера"
    ),
    row!(
        "Search bots, tags & groups",
        "Bot・タグ・グループを検索",
        "Bot, 태그 및 그룹 검색",
        "Bots, Tags & Gruppen durchsuchen",
        "Rechercher des Bots, tags et groupes",
        "Buscar Bots, etiquetas y grupos",
        "Buscar Bots, tags e grupos",
        "Поиск Bot, тегов и групп"
    ),
    row!(
        "New group name",
        "新しいグループ名",
        "새 그룹 이름",
        "Neuer Gruppenname",
        "Nom du nouveau groupe",
        "Nombre del nuevo grupo",
        "Nome do novo grupo",
        "Название новой группы"
    ),
    row!(
        "Requires at least 2 Bots",
        "少なくとも 2 体の Bot が必要です",
        "최소 2개의 Bot이 필요합니다",
        "Mindestens 2 Bots erforderlich",
        "Nécessite au moins 2 Bots",
        "Requiere al menos 2 Bots",
        "Requer pelo menos 2 Bots",
        "Требуется минимум 2 Bot"
    ),
    row!(
        "Import from Disk",
        "ディスクからインポート",
        "디스크에서 가져오기",
        "Von Datenträger importieren",
        "Importer depuis le disque",
        "Importar desde el disco",
        "Importar do disco",
        "Импорт с диска"
    ),
    row!(
        "Running 1 background task",
        "1 件のバックグラウンドタスクを実行中",
        "백그라운드 작업 1개 실행 중",
        "1 Hintergrundaufgabe läuft",
        "1 tâche en arrière-plan en cours",
        "Ejecutando 1 tarea en segundo plano",
        "Executando 1 tarefa em segundo plano",
        "Выполняется 1 фоновая задача"
    ),
    row!(
        "Running {count} background tasks",
        "{count} 件のバックグラウンドタスクを実行中",
        "백그라운드 작업 {count}개 실행 중",
        "{count} Hintergrundaufgaben laufen",
        "{count} tâches en arrière-plan en cours",
        "Ejecutando {count} tareas en segundo plano",
        "Executando {count} tarefas em segundo plano",
        "Выполняется фоновых задач: {count}"
    ),
    row!(
        "1 managed session active",
        "1 件の管理セッションが稼働中",
        "관리 세션 1개 활성",
        "1 verwaltete Sitzung aktiv",
        "1 session gérée active",
        "1 sesión gestionada activa",
        "1 sessão gerenciada ativa",
        "Активна 1 управляемая сессия"
    ),
    row!(
        "{count} managed sessions active",
        "{count} 件の管理セッションが稼働中",
        "관리 세션 {count}개 활성",
        "{count} verwaltete Sitzungen aktiv",
        "{count} sessions gérées actives",
        "{count} sesiones gestionadas activas",
        "{count} sessões gerenciadas ativas",
        "Активных управляемых сессий: {count}"
    ),
    row!(
        "Waiting · {title}",
        "待機中 · {title}",
        "대기 중 · {title}",
        "Wartet · {title}",
        "En attente · {title}",
        "Esperando · {title}",
        "Aguardando · {title}",
        "Ожидание · {title}"
    ),
    row!(
        "Show {count} earlier topics",
        "以前の {count} 件のトピックを表示",
        "이전 토픽 {count}개 더 보기",
        "{count} frühere Themen anzeigen",
        "Afficher {count} sujets plus anciens",
        "Mostrar {count} temas anteriores",
        "Mostrar {count} tópicos anteriores",
        "Показать более ранние темы ({count})"
    ),
    row!(
        "Hide earlier topics",
        "以前のトピックを折りたたむ",
        "이전 토픽 접기",
        "Frühere Themen ausblenden",
        "Masquer les sujets plus anciens",
        "Ocultar temas anteriores",
        "Ocultar tópicos anteriores",
        "Скрыть более ранние темы"
    ),
    row!(
        "PR watch",
        "PR 監視",
        "PR 감시",
        "PR-Beobachtung",
        "Suivi de PR",
        "Seguimiento de PR",
        "Monitor de PR",
        "Отслеживание PR"
    ),
    row!(
        "Check back",
        "定期確認",
        "다시 확인",
        "Später prüfen",
        "Vérification ultérieure",
        "Revisar luego",
        "Verificar depois",
        "Проверить позже"
    ),
    row!(
        "Quota resume",
        "クォータ再開",
        "할당량 복구",
        "Kontingent-Fortsetzung",
        "Reprise du quota",
        "Reanudación de cuota",
        "Retomada de cota",
        "Возобновление квоты"
    ),
    row!(
        "Remote task",
        "リモートタスク",
        "원격 작업",
        "Remote-Aufgabe",
        "Tâche distante",
        "Tarea remota",
        "Tarefa remota",
        "Удалённая задача"
    ),
    row!(
        "Allow",
        "許可",
        "허용",
        "Erlauben",
        "Autoriser",
        "Permitir",
        "Permitir",
        "Разрешить"
    ),
    row!(
        "Always",
        "常に許可",
        "항상 허용",
        "Immer",
        "Toujours",
        "Siempre",
        "Sempre",
        "Всегда"
    ),
    row!(
        "Back to Activity",
        "アクティビティへ戻る",
        "활동으로 돌아가기",
        "Zurück zur Aktivität",
        "Retour à l'activité",
        "Volver a Actividad",
        "Voltar para Atividade",
        "Назад к активности"
    ),
    row!(
        "Cancel all",
        "すべてキャンセル",
        "모두 취소",
        "Alle abbrechen",
        "Tout annuler",
        "Cancelar todo",
        "Cancelar tudo",
        "Отменить все"
    ),
    row!(
        "Cancel all {count} stale items?",
        "滞留中の {count} 件をすべてキャンセルしますか？",
        "오래된 항목 {count}개를 모두 취소할까요?",
        "Alle {count} veralteten Einträge abbrechen?",
        "Annuler les {count} éléments inactifs ?",
        "¿Cancelar los {count} elementos inactivos?",
        "Cancelar todos os {count} itens parados?",
        "Отменить все устаревшие задачи ({count})?"
    ),
    row!(
        "Cancel items",
        "項目をキャンセル",
        "항목 취소",
        "Einträge abbrechen",
        "Annuler les éléments",
        "Cancelar elementos",
        "Cancelar itens",
        "Отменить задачи"
    ),
    row!(
        "Canceled",
        "キャンセル済み",
        "취소됨",
        "Abgebrochen",
        "Annulé",
        "Cancelado",
        "Cancelado",
        "Отменено"
    ),
    row!(
        "Closed",
        "クローズ済み",
        "종료됨",
        "Geschlossen",
        "Fermés",
        "Cerrados",
        "Fechados",
        "Закрытые"
    ),
    row!(
        "Deny",
        "拒否",
        "거부",
        "Ablehnen",
        "Refuser",
        "Denegar",
        "Negar",
        "Запретить"
    ),
    row!(
        "In Progress",
        "進行中",
        "진행 중",
        "In Bearbeitung",
        "En cours",
        "En curso",
        "Em andamento",
        "В работе"
    ),
    row!(
        "Item",
        "項目",
        "항목",
        "Eintrag",
        "Élément",
        "Elemento",
        "Item",
        "Задача"
    ),
    row!(
        "Loading closed items",
        "クローズ済み項目を読み込み中",
        "종료된 항목을 불러오는 중",
        "Geschlossene Einträge werden geladen",
        "Chargement des éléments fermés",
        "Cargando elementos cerrados",
        "Carregando itens fechados",
        "Загрузка закрытых задач"
    ),
    row!(
        "Main",
        "メイン",
        "메인",
        "Hauptthema",
        "Principal",
        "Principal",
        "Principal",
        "Основная"
    ),
    row!(
        "No additional summary recorded yet.",
        "追加の要約はまだ記録されていません。",
        "기록된 추가 요약이 아직 없습니다.",
        "Noch keine zusätzliche Zusammenfassung vorhanden.",
        "Aucun résumé supplémentaire enregistré.",
        "Aún no hay un resumen adicional.",
        "Nenhum resumo adicional registrado ainda.",
        "Дополнительное описание пока отсутствует."
    ),
    row!(
        "No closed items yet.",
        "クローズ済みの項目はまだありません。",
        "종료된 항목이 아직 없습니다.",
        "Noch keine geschlossenen Einträge.",
        "Aucun élément fermé pour le moment.",
        "Aún no hay elementos cerrados.",
        "Nenhum item fechado ainda.",
        "Закрытых задач пока нет."
    ),
    row!(
        "No items waiting on you.",
        "確認待ちの項目はありません。",
        "확인이 필요한 항목이 없습니다.",
        "Keine Einträge warten auf dich.",
        "Aucun élément n'attend votre réponse.",
        "No hay elementos esperando tu respuesta.",
        "Nenhum item aguardando você.",
        "Нет задач, ожидающих вашего ответа."
    ),
    row!(
        "No matching items.",
        "一致する項目がありません。",
        "일치하는 항목이 없습니다.",
        "Keine passenden Einträge.",
        "Aucun élément correspondant.",
        "No hay elementos coincidentes.",
        "Nenhum item correspondente.",
        "Подходящих задач не найдено."
    ),
    row!(
        "Open details",
        "詳細を開く",
        "상세 보기",
        "Details öffnen",
        "Ouvrir les détails",
        "Abrir detalles",
        "Abrir detalhes",
        "Открыть детали"
    ),
    row!(
        "Planned",
        "予定",
        "계획됨",
        "Geplant",
        "Planifié",
        "Planificado",
        "Planejado",
        "Запланировано"
    ),
    row!(
        "Reply about #{number}",
        "#{number} について返信",
        "#{number}에 대해 답장",
        "Zu #{number} antworten",
        "Répondre à propos de #{number}",
        "Responder sobre #{number}",
        "Responder sobre #{number}",
        "Ответить по #{number}"
    ),
    row!(
        "Search items",
        "項目を検索",
        "항목 검색",
        "Einträge durchsuchen",
        "Rechercher des éléments",
        "Buscar elementos",
        "Buscar itens",
        "Поиск задач"
    ),
    row!(
        "Snooze",
        "スヌーズ",
        "다시 알림",
        "Schlummern",
        "Reporter",
        "Posponer",
        "Adiar",
        "Отложить"
    ),
    row!(
        "Snooze until",
        "次の時刻まで保留",
        "다시 알림 시점",
        "Erinnern bis",
        "Reporter jusqu'à",
        "Posponer hasta",
        "Adiar até",
        "Отложить до"
    ),
    row!(
        "Snoozed",
        "スヌーズ中",
        "보류됨",
        "Verschoben",
        "Reporté",
        "Pospuesto",
        "Adiado",
        "Отложено"
    ),
    row!(
        "Snoozed · {time}",
        "スヌーズ · {time}",
        "보류 · {time}",
        "Verschoben · {time}",
        "Reporté · {time}",
        "Pospuesto · {time}",
        "Adiado · {time}",
        "Отложено · {time}"
    ),
    row!(
        "Stale",
        "滞留中",
        "오래됨",
        "Veraltet",
        "Inactif",
        "Inactivo",
        "Parado",
        "Устарело"
    ),
    row!(
        "Stale >5d",
        "5日以上滞留",
        "5일 이상 정체",
        "Veraltet >5T",
        "Inactif >5j",
        "Inactivo >5d",
        "Parado >5d",
        "Без движения >5д"
    ),
    row!(
        "Summary",
        "要約",
        "요약",
        "Zusammenfassung",
        "Résumé",
        "Resumen",
        "Resumo",
        "Сводка"
    ),
    row!(
        "This item is no longer open.",
        "この項目はすでにクローズされています。",
        "이 항목은 더 이상 열려 있지 않습니다.",
        "Dieser Eintrag ist nicht mehr offen.",
        "Cet élément n'est plus ouvert.",
        "Este elemento ya no está abierto.",
        "Este item não está mais aberto.",
        "Эта задача больше не открыта."
    ),
    row!(
        "Topic · {name}",
        "トピック · {name}",
        "토픽 · {name}",
        "Thema · {name}",
        "Sujet · {name}",
        "Tema · {name}",
        "Tópico · {name}",
        "Тема · {name}"
    ),
    row!(
        "Updated {time}",
        "更新: {time}",
        "업데이트: {time}",
        "Aktualisiert: {time}",
        "Mis à jour : {time}",
        "Actualizado: {time}",
        "Atualizado: {time}",
        "Обновлено: {time}"
    ),
    row!(
        "Waiting on your decision",
        "あなたの確認を待っています",
        "결정을 기다리는 중",
        "Wartet auf deine Entscheidung",
        "En attente de votre décision",
        "Esperando tu decisión",
        "Aguardando sua decisão",
        "Ожидает вашего решения"
    ),
    row!(
        "Active & needs you only",
        "稼働中・確認待ちのみ",
        "활성 및 확인 필요만 보기",
        "Nur aktive & offene",
        "Actifs et en attente uniquement",
        "Solo activos y pendientes",
        "Apenas ativos e pendentes",
        "Только активные и ожидающие"
    ),
    row!(
        "Active Work",
        "進行中の作業",
        "진행 중인 작업",
        "Aktive Aufgaben",
        "Travaux en cours",
        "Trabajo activo",
        "Trabalho ativo",
        "Активные задачи"
    ),
    row!(
        "All quiet in this group",
        "このグループに進行中の動きはありません",
        "이 그룹에 진행 중인 활동이 없습니다",
        "Derzeit ruhig in dieser Gruppe",
        "Aucune activité en cours dans ce groupe",
        "Sin actividad en curso en este grupo",
        "Nenhuma atividade em andamento neste grupo",
        "В этой группе сейчас нет активных задач"
    ),
    row!(
        "Background worker",
        "バックグラウンドタスク",
        "백그라운드 작업",
        "Hintergrundaufgabe",
        "Tâche d'arrière-plan",
        "Tarea en segundo plano",
        "Tarefa em segundo plano",
        "Фоновая задача"
    ),
    row!(
        "Clear filters",
        "フィルターを解除",
        "필터 초기화",
        "Filter zurücksetzen",
        "Effacer les filtres",
        "Limpiar filtros",
        "Limpar filtros",
        "Сбросить фильтры"
    ),
    row!(
        "Confirm delete group",
        "グループ削除を確定",
        "그룹 삭제 확인",
        "Löschen bestätigen",
        "Confirmer la suppression",
        "Confirmar eliminación",
        "Confirmar exclusão",
        "Подтвердить удаление группы"
    ),
    row!(
        "Filters active",
        "フィルター適用中",
        "필터 적용됨",
        "Filter aktiv",
        "Filtres actifs",
        "Filtros activos",
        "Filtros ativos",
        "Фильтры активны"
    ),
    row!(
        "Hide paused Bots",
        "一時停止中の Bot を非表示",
        "일시중지된 Bot 숨기기",
        "Pausierte Bots ausblenden",
        "Masquer les Bots en pause",
        "Ocultar Bots en pausa",
        "Ocultar Bots pausados",
        "Скрыть приостановленных Bot"
    ),
    row!(
        "Manage members & routing",
        "メンバーとルーティングを管理",
        "멤버 및 라우팅 관리",
        "Mitglieder & Routing verwalten",
        "Gérer les membres et le routage",
        "Gestionar miembros y enrutamiento",
        "Gerenciar membros e roteamento",
        "Управлять участниками и маршрутизацией"
    ),
    row!(
        "Move down",
        "下へ移動",
        "아래로 이동",
        "Nach unten",
        "Descendre",
        "Mover abajo",
        "Mover para baixo",
        "Переместить вниз"
    ),
    row!(
        "Move up",
        "上へ移動",
        "위로 이동",
        "Nach oben",
        "Monter",
        "Mover arriba",
        "Mover para cima",
        "Переместить вверх"
    ),
    row!(
        "No matching activity",
        "条件に一致するアクティビティはありません",
        "조건에 맞는 활동이 없습니다",
        "Keine passende Aktivität",
        "Aucune activité correspondante",
        "No hay actividad coincidente",
        "Nenhuma atividade correspondente",
        "Нет подходящей активности"
    ),
    row!(
        "Only dissolves the group; Bots stay intact",
        "グループのみを解除し、Bot は削除されません",
        "그룹만 해제되며 Bot은 삭제되지 않습니다",
        "Löst nur die Gruppe auf; Bots bleiben erhalten",
        "Dissout uniquement le groupe ; les Bots restent intacts",
        "Solo disuelve el grupo; los Bots permanecen intactos",
        "Apenas dissolve o grupo; os Bots permanecem intactos",
        "Удаляется только группа; сами Bot сохраняются"
    ),
    row!(
        "Open group",
        "グループを開く",
        "그룹 열기",
        "Gruppe öffnen",
        "Ouvrir le groupe",
        "Abrir grupo",
        "Abrir grupo",
        "Открыть группу"
    ),
    row!(
        "Open inspector",
        "詳細パネルを開く",
        "상세 패널 열기",
        "Inspektor öffnen",
        "Ouvrir l'inspecteur",
        "Abrir inspector",
        "Abrir inspetor",
        "Открыть инспектор"
    ),
    row!(
        "Reset filters",
        "フィルターをリセット",
        "필터 재설정",
        "Filter zurücksetzen",
        "Réinitialiser les filtres",
        "Restablecer filtros",
        "Redefinir filtros",
        "Сбросить фильтры"
    ),
    row!(
        "Smart",
        "スマート",
        "스마트 정렬",
        "Intelligent",
        "Intelligent",
        "Inteligente",
        "Inteligente",
        "Умная"
    ),
    row!(
        "Status filter",
        "状態フィルター",
        "상태 필터",
        "Statusfilter",
        "Filtre d'état",
        "Filtro de estado",
        "Filtro de status",
        "Фильтр статуса"
    ),
    row!(
        "View",
        "表示",
        "보기",
        "Anzeigen",
        "Voir",
        "Ver",
        "Ver",
        "Открыть"
    ),
    row!(
        "{count} active background tasks",
        "バックグラウンドタスク {count} 件が進行中",
        "백그라운드 작업 {count}개 진행 중",
        "{count} aktive Hintergrundaufgaben",
        "{count} tâches d'arrière-plan actives",
        "{count} tareas en segundo plano activas",
        "{count} tarefas em segundo plano ativas",
        "{count} активных фоновых задач"
    ),
    row!(
        "{count} need you",
        "確認待ち {count} 件",
        "확인 필요 {count}건",
        "{count} warten auf dich",
        "{count} en attente",
        "{count} pendientes",
        "{count} pendentes",
        "Ждут вас: {count}"
    ),
    row!(
        "{members} members · {mode}",
        "{members} 人のメンバー · {mode}",
        "멤버 {members}명 · {mode}",
        "{members} Mitglieder · {mode}",
        "{members} membres · {mode}",
        "{members} miembros · {mode}",
        "{members} membros · {mode}",
        "Участников: {members} · {mode}"
    ),
    row!(
        "{ny} need you · {members} members",
        "確認待ち {ny} 件 · {members} 人のメンバー",
        "확인 필요 {ny}건 · 멤버 {members}명",
        "{ny} warten auf dich · {members} Mitglieder",
        "{ny} en attente · {members} membres",
        "{ny} pendientes · {members} miembros",
        "{ny} pendentes · {members} membros",
        "Ждут вас: {ny} · Участников: {members}"
    ),
    row!(
        "{ny} need you · {run} running",
        "確認待ち {ny} 件 · {run} 件稼働中",
        "확인 필요 {ny}건 · {run}개 실행 중",
        "{ny} warten auf dich · {run} aktiv",
        "{ny} en attente · {run} en cours",
        "{ny} pendientes · {run} en curso",
        "{ny} pendentes · {run} em execução",
        "Ждут вас: {ny} · В работе: {run}"
    ),
    row!(
        "{run} running · {members} members",
        "{run} 件稼働中 · {members} 人のメンバー",
        "{run}개 실행 중 · 멤버 {members}명",
        "{run} aktiv · {members} Mitglieder",
        "{run} en cours · {members} membres",
        "{run} en curso · {members} miembros",
        "{run} em execução · {members} membros",
        "В работе: {run} · Участников: {members}"
    ),
    row!(
        "Automation & Watches",
        "自動化とウォッチ",
        "자동화 및 모니터링",
        "Automation & Überwachung",
        "Automatisation et suivis",
        "Automatización y seguimientos",
        "Automação e acompanhamentos",
        "Автоматизация и отслеживание"
    ),
    row!(
        "Cancel watch",
        "ウォッチを解除",
        "모니터링 취소",
        "Überwachung abbrechen",
        "Annuler le suivi",
        "Cancelar seguimiento",
        "Cancelar acompanhamento",
        "Отменить отслеживание"
    ),
    row!(
        "Confirm delete routine",
        "ルーチン削除を確定",
        "루틴 삭제 확인",
        "Routine löschen bestätigen",
        "Confirmer la suppression",
        "Confirmar eliminación",
        "Confirmar exclusão",
        "Подтвердить удаление задачи"
    ),
    row!(
        "Delete routine",
        "ルーチンを削除",
        "루틴 삭제",
        "Routine löschen",
        "Supprimer la routine",
        "Eliminar rutina",
        "Excluir rotina",
        "Удалить регулярную задачу"
    ),
    row!(
        "Failed",
        "失敗",
        "실패",
        "Fehlgeschlagen",
        "Échec",
        "Error",
        "Falhou",
        "Ошибка"
    ),
    row!(
        "Help me set up a recurring task: ",
        "定期タスクを設定してください：",
        "반복 작업을 설정해 주세요: ",
        "Hilf mir, eine wiederkehrende Aufgabe einzurichten: ",
        "Aide-moi à configurer une tâche récurrente : ",
        "Ayúdame a configurar una tarea recurrente: ",
        "Ajude-me a configurar uma tarefa recorrente: ",
        "Помоги настроить регулярную задачу: "
    ),
    row!(
        "Quick add form",
        "クイック追加フォーム",
        "빠른 추가 양식",
        "Schnellformular",
        "Formulaire rapide",
        "Formulario rápido",
        "Formulário rápido",
        "Быстрая форма"
    ),
    row!(
        "Run now",
        "今すぐ実行",
        "지금 실행",
        "Jetzt ausführen",
        "Exécuter maintenant",
        "Ejecutar ahora",
        "Executar agora",
        "Запустить сейчас"
    ),
    row!(
        "Schedule in chat",
        "チャットで予定を作成",
        "채팅에서 예약",
        "Im Chat planen",
        "Planifier dans le chat",
        "Programar en el chat",
        "Agendar no chat",
        "Настроить в чате"
    ),
    row!(
        "Show all watches ({count})",
        "すべてのウォッチを表示（{count}）",
        "모든 모니터링 표시 ({count})",
        "Alle Überwachungen anzeigen ({count})",
        "Afficher tous les suivis ({count})",
        "Mostrar todos los seguimientos ({count})",
        "Mostrar todos os acompanhamentos ({count})",
        "Показать все отслеживания ({count})"
    ),
    row!(
        "{failed} failed · {active} active",
        "{failed} 件失敗 · {active} 件有効",
        "실패 {failed}건 · 활성 {active}건",
        "{failed} fehlgeschlagen · {active} aktiv",
        "{failed} en échec · {active} actifs",
        "{failed} con error · {active} activos",
        "{failed} com falha · {active} ativos",
        "Ошибок: {failed} · Активных: {active}"
    ),
    row!(
        "Back to Details",
        "詳細に戻る",
        "상세로 돌아가기",
        "Zurück zu Details",
        "Retour aux détails",
        "Volver a Detalles",
        "Voltar para Detalhes",
        "Назад к деталям"
    ),
    row!(
        "Delete this routine?",
        "この定期タスクを削除しますか？",
        "이 정기 작업을 삭제하시겠습니까?",
        "Diese Routine löschen?",
        "Supprimer cette routine ?",
        "¿Eliminar esta rutina?",
        "Excluir esta rotina?",
        "Удалить эту рутину?"
    ),
    row!(
        "No routines yet. Add one here or ask this Bot in chat.",
        "定期タスクはまだありません。ここで追加するか、チャットで Bot に依頼してください。",
        "정기 작업이 아직 없습니다. 여기서 추가하거나 채팅에서 Bot에게 요청하세요.",
        "Noch keine Routinen. Hier hinzufügen oder den Bot im Chat bitten.",
        "Aucune routine pour le moment. Ajoutez-en une ici ou demandez au Bot dans le chat.",
        "Aún no hay rutinas. Agrega una aquí o pídeselo al Bot en el chat.",
        "Nenhuma rotina ainda. Adicione aqui ou peça ao Bot no chat.",
        "Рутин пока нет. Добавьте здесь или попросите Bot в чате."
    ),
    row!(
        "Team Activity",
        "チーム活動",
        "팀 활동",
        "Teamaktivität",
        "Activité d'équipe",
        "Actividad del equipo",
        "Atividade da equipe",
        "Активность команды"
    ),
    row!(
        "Sessions",
        "セッション履歴",
        "세션 기록",
        "Sitzungen",
        "Sessions",
        "Sesiones",
        "Sessões",
        "Сессии"
    ),
    row!(
        "New session",
        "新規セッション",
        "새 세션",
        "Neue Sitzung",
        "Nouvelle session",
        "Nueva sesión",
        "Nova sessão",
        "Новая сессия"
    ),
    row!(
        "No sessions yet.",
        "セッションはまだありません。",
        "아직 세션이 없습니다.",
        "Noch keine Sitzungen.",
        "Aucune session pour le moment.",
        "Aún no hay sesiones.",
        "Nenhuma sessão ainda.",
        "Сессий пока нет."
    ),
    row!(
        "Please schedule a recurring routine for me: ",
        "定期タスクをスケジュールしてください：",
        "정기 작업을 예약해 주세요: ",
        "Bitte plane eine wiederkehrende Routine für mich: ",
        "Merci de planifier une routine récurrente pour moi : ",
        "Por favor programa una rutina recurrente para mí: ",
        "Por favor agende uma rotina recorrente para mim: ",
        "Пожалуйста, запланируй для меня регулярную задачу: "
    ),
    row!(
        "Load earlier messages",
        "以前のメッセージを読み込む",
        "이전 메시지 불러오기",
        "Ältere Nachrichten laden",
        "Charger les messages précédents",
        "Cargar mensajes anteriores",
        "Carregar mensagens anteriores",
        "Загрузить более ранние сообщения"
    ),
    row!(
        "Loading earlier messages…",
        "以前のメッセージを読み込み中…",
        "이전 메시지 불러오는 중…",
        "Ältere Nachrichten werden geladen…",
        "Chargement des messages précédents…",
        "Cargando mensajes anteriores…",
        "Carregando mensagens anteriores…",
        "Загрузка более ранних сообщений…"
    ),
    row!(
        "Sort list",
        "リストの並び順",
        "목록 정렬",
        "Liste sortieren",
        "Trier la liste",
        "Ordenar lista",
        "Ordenar lista",
        "Сортировка списка"
    ),
    row!(
        "Sort topics",
        "トピックの並び順",
        "토픽 정렬",
        "Themen sortieren",
        "Trier les sujets",
        "Ordenar temas",
        "Ordenar tópicos",
        "Сортировка тем"
    ),
    row!(
        "Creation time",
        "作成日時",
        "생성 시간",
        "Erstellungszeit",
        "Date de création",
        "Fecha de creación",
        "Data de criação",
        "Время создания"
    ),
    row!(
        "Manual order",
        "手動順",
        "수동 정렬",
        "Manuelle Reihenfolge",
        "Ordre manuel",
        "Orden manual",
        "Ordem manual",
        "Ручной порядок"
    ),
    row!(
        "Last updated",
        "最終更新日時",
        "최근 업데이트",
        "Zuletzt aktualisiert",
        "Dernière mise à jour",
        "Última actualización",
        "Última atualização",
        "Последнее обновление"
    ),
    row!(
        "Linked",
        "連携",
        "연동",
        "Verbunden",
        "Liés",
        "Vinculados",
        "Vinculados",
        "Связанные"
    ),
    row!(
        "Connect",
        "接続",
        "연결",
        "Verbinden",
        "Connecter",
        "Conectar",
        "Conectar",
        "Подключить"
    ),
    row!(
        "Link",
        "連携を追加",
        "연동 추가",
        "Verbinden",
        "Lier",
        "Vincular",
        "Vincular",
        "Связать"
    ),
    row!(
        "New group",
        "新規グループ",
        "새 그룹",
        "Neue Gruppe",
        "Nouveau groupe",
        "Nuevo grupo",
        "Novo grupo",
        "Новая группа"
    ),
    row!(
        "{count} groups",
        "{count} 件のグループ",
        "그룹 {count}개",
        "{count} Gruppen",
        "{count} groupes",
        "{count} grupos",
        "{count} grupos",
        "Групп: {count}"
    ),
    row!(
        "Connected {count}",
        "接続済み {count}",
        "연결됨 {count}",
        "Verbunden: {count}",
        "Connectés : {count}",
        "Conectados: {count}",
        "Conectados: {count}",
        "Подключено: {count}"
    ),
    row!(
        "Connected {count} · {attention} need you",
        "接続済み {count} · 要確認 {attention}",
        "연결됨 {count} · 확인 필요 {attention}",
        "Verbunden: {count} · {attention} offen",
        "Connectés : {count} · {attention} à valider",
        "Conectados: {count} · {attention} pendientes",
        "Conectados: {count} · {attention} pendentes",
        "Подключено: {count} · ждут вас: {attention}"
    ),
    row!(
        "{online} online · {total} linked",
        "{online} オンライン · 連携 {total}",
        "온라인 {online} · 연동 {total}",
        "{online} online · {total} verbunden",
        "{online} en ligne · {total} liés",
        "{online} en línea · {total} vinculados",
        "{online} online · {total} vinculados",
        "В сети: {online} · связано: {total}"
    ),
    row!(
        "No matches in {tab}",
        "「{tab}」に一致する項目はありません",
        "「{tab}」에 일치하는 항목이 없습니다",
        "Keine Treffer in „{tab}“",
        "Aucun résultat dans « {tab} »",
        "Sin resultados en «{tab}»",
        "Sem resultados em “{tab}”",
        "В «{tab}» ничего не найдено"
    ),
    row!(
        "Found {count} in All",
        "「すべて」に {count} 件の結果があります",
        "「전체」에서 {count}개 결과를 찾았습니다",
        "{count} Treffer in „Alle“ gefunden",
        "{count} résultats trouvés dans « Tous »",
        "{count} resultados en «Todos»",
        "{count} resultados em “Todos”",
        "Найдено в «Все»: {count}"
    ),
    row!(
        "Show all results",
        "すべての結果を表示",
        "전체 결과 보기",
        "Alle Ergebnisse anzeigen",
        "Afficher tous les résultats",
        "Mostrar todos los resultados",
        "Mostrar todos os resultados",
        "Показать все результаты"
    ),
    row!(
        "{label} · {count} need you",
        "{label} · 要確認 {count} 件",
        "{label} · 확인 필요 {count}건",
        "{label} · {count} warten auf dich",
        "{label} · {count} en attente",
        "{label} · {count} requieren tu atención",
        "{label} · {count} precisam de você",
        "{label} · ждут вас: {count}"
    ),
    row!(
        "{label} · {count} unread",
        "{label} · 未読 {count} 件",
        "{label} · 읽지 않음 {count}건",
        "{label} · {count} ungelesen",
        "{label} · {count} non lus",
        "{label} · {count} sin leer",
        "{label} · {count} não lidas",
        "{label} · непрочитанных: {count}"
    ),
];

pub fn lookup(locale: BotSpaceLocale, en: &str) -> Option<&'static str> {
    let row = ROWS.iter().find(|r| r.en == en)?;
    match locale {
        BotSpaceLocale::En | BotSpaceLocale::ZhCn | BotSpaceLocale::ZhTw => None,
        BotSpaceLocale::Ja => Some(row.ja),
        BotSpaceLocale::Ko => Some(row.ko),
        BotSpaceLocale::De => Some(row.de),
        BotSpaceLocale::Fr => Some(row.fr),
        BotSpaceLocale::Es => Some(row.es),
        BotSpaceLocale::PtBr => Some(row.pt_br),
        BotSpaceLocale::Ru => Some(row.ru),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_i18n_row_is_non_empty_for_all_locales() {
        for row in ROWS {
            assert!(!row.en.is_empty());
            for locale in [
                BotSpaceLocale::Ja,
                BotSpaceLocale::Ko,
                BotSpaceLocale::De,
                BotSpaceLocale::Fr,
                BotSpaceLocale::Es,
                BotSpaceLocale::PtBr,
                BotSpaceLocale::Ru,
            ] {
                let translated = lookup(locale, row.en)
                    .unwrap_or_else(|| panic!("missing {locale:?} for {:?}", row.en));
                assert!(!translated.is_empty(), "{locale:?} empty for {:?}", row.en);
            }
        }
    }
}
