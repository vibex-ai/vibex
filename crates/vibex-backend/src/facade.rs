use std::sync::{Arc, Mutex};

use crate::{
    AgentBackend, ArchiveBackend, BackendCapabilitySnapshot, BotBackend, BrowserBackend,
    ComputerBackend, DataBackend, DeviceBackend, DisconnectedBackend, FileBackend, ForgeBackend,
    GitBackend, ManagementBackend, MediaBackend, OfficeBackend, PdfBackend, PhoneBackend,
    PluginBackend, SidebarBackend, TerminalBackend, WorkspaceBackend,
};

#[derive(Clone)]
pub struct BackendFacade {
    capabilities: Arc<Mutex<BackendCapabilitySnapshot>>,
    agent: Arc<dyn AgentBackend>,
    workspace: Arc<dyn WorkspaceBackend>,
    file: Arc<dyn FileBackend>,
    git: Arc<dyn GitBackend>,
    terminal: Arc<dyn TerminalBackend>,
    browser: Arc<dyn BrowserBackend>,
    phone: Arc<dyn PhoneBackend>,
    computer: Arc<dyn ComputerBackend>,
    office: Arc<dyn OfficeBackend>,
    pdf: Arc<dyn PdfBackend>,
    data: Arc<dyn DataBackend>,
    archive: Arc<dyn ArchiveBackend>,
    media: Arc<dyn MediaBackend>,
    management: Arc<dyn ManagementBackend>,
    device: Arc<dyn DeviceBackend>,
    sidebar: Arc<dyn SidebarBackend>,
    bot: Arc<dyn BotBackend>,
    forge: Arc<dyn ForgeBackend>,
    plugin: Arc<dyn PluginBackend>,
}

impl BackendFacade {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        capabilities: BackendCapabilitySnapshot,
        agent: Arc<dyn AgentBackend>,
        workspace: Arc<dyn WorkspaceBackend>,
        file: Arc<dyn FileBackend>,
        git: Arc<dyn GitBackend>,
        terminal: Arc<dyn TerminalBackend>,
        browser: Arc<dyn BrowserBackend>,
        management: Arc<dyn ManagementBackend>,
        device: Arc<dyn DeviceBackend>,
        sidebar: Arc<dyn SidebarBackend>,
    ) -> Self {
        Self::new_shared(
            Arc::new(Mutex::new(capabilities)),
            agent,
            workspace,
            file,
            git,
            terminal,
            browser,
            management,
            device,
            sidebar,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn new_shared(
        capabilities: Arc<Mutex<BackendCapabilitySnapshot>>,
        agent: Arc<dyn AgentBackend>,
        workspace: Arc<dyn WorkspaceBackend>,
        file: Arc<dyn FileBackend>,
        git: Arc<dyn GitBackend>,
        terminal: Arc<dyn TerminalBackend>,
        browser: Arc<dyn BrowserBackend>,
        management: Arc<dyn ManagementBackend>,
        device: Arc<dyn DeviceBackend>,
        sidebar: Arc<dyn SidebarBackend>,
    ) -> Self {
        Self {
            capabilities,
            agent,
            workspace,
            file,
            git,
            terminal,
            browser,
            phone: Arc::new(DisconnectedBackend),
            computer: Arc::new(DisconnectedBackend),
            office: Arc::new(DisconnectedBackend),
            pdf: Arc::new(DisconnectedBackend),
            data: Arc::new(DisconnectedBackend),
            archive: Arc::new(DisconnectedBackend),
            media: Arc::new(DisconnectedBackend),
            management,
            device,
            sidebar,
            bot: Arc::new(DisconnectedBackend),
            forge: Arc::new(DisconnectedBackend),
            plugin: Arc::new(DisconnectedBackend),
        }
    }

    pub fn with_phone(mut self, phone: Arc<dyn PhoneBackend>) -> Self {
        self.phone = phone;
        self
    }

    pub fn with_computer(mut self, computer: Arc<dyn ComputerBackend>) -> Self {
        self.computer = computer;
        self
    }

    pub fn with_office(mut self, office: Arc<dyn OfficeBackend>) -> Self {
        self.office = office;
        self
    }

    pub fn with_pdf(mut self, pdf: Arc<dyn PdfBackend>) -> Self {
        self.pdf = pdf;
        self
    }

    pub fn with_data(mut self, data: Arc<dyn DataBackend>) -> Self {
        self.data = data;
        self
    }

    pub fn with_archive(mut self, archive: Arc<dyn ArchiveBackend>) -> Self {
        self.archive = archive;
        self
    }

    pub fn with_media(mut self, media: Arc<dyn MediaBackend>) -> Self {
        self.media = media;
        self
    }

    pub fn with_bot(mut self, bot: Arc<dyn BotBackend>) -> Self {
        self.bot = bot;
        self
    }

    pub fn with_forge(mut self, forge: Arc<dyn ForgeBackend>) -> Self {
        self.forge = forge;
        self
    }

    pub fn with_plugin(mut self, plugin: Arc<dyn PluginBackend>) -> Self {
        self.plugin = plugin;
        self
    }

    pub fn capabilities(&self) -> BackendCapabilitySnapshot {
        self.capabilities
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub fn replace_capabilities(&self, capabilities: BackendCapabilitySnapshot) {
        *self
            .capabilities
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = capabilities;
    }

    pub fn agent(&self) -> &Arc<dyn AgentBackend> {
        &self.agent
    }

    pub fn workspace(&self) -> &Arc<dyn WorkspaceBackend> {
        &self.workspace
    }

    pub fn file(&self) -> &Arc<dyn FileBackend> {
        &self.file
    }

    pub fn git(&self) -> &Arc<dyn GitBackend> {
        &self.git
    }

    pub fn terminal(&self) -> &Arc<dyn TerminalBackend> {
        &self.terminal
    }

    pub fn browser(&self) -> &Arc<dyn BrowserBackend> {
        &self.browser
    }

    pub fn phone(&self) -> &Arc<dyn PhoneBackend> {
        &self.phone
    }

    pub fn computer(&self) -> &Arc<dyn ComputerBackend> {
        &self.computer
    }

    pub fn office(&self) -> &Arc<dyn OfficeBackend> {
        &self.office
    }

    pub fn pdf(&self) -> &Arc<dyn PdfBackend> {
        &self.pdf
    }

    pub fn data(&self) -> &Arc<dyn DataBackend> {
        &self.data
    }

    pub fn archive(&self) -> &Arc<dyn ArchiveBackend> {
        &self.archive
    }

    pub fn media(&self) -> &Arc<dyn MediaBackend> {
        &self.media
    }

    pub fn management(&self) -> &Arc<dyn ManagementBackend> {
        &self.management
    }

    pub fn device(&self) -> &Arc<dyn DeviceBackend> {
        &self.device
    }

    pub fn sidebar(&self) -> &Arc<dyn SidebarBackend> {
        &self.sidebar
    }

    pub fn bot(&self) -> &Arc<dyn BotBackend> {
        &self.bot
    }

    pub fn forge(&self) -> &Arc<dyn ForgeBackend> {
        &self.forge
    }

    pub fn plugin(&self) -> &Arc<dyn PluginBackend> {
        &self.plugin
    }
}
