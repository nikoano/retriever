import AVFoundation
import ImageIO
import PhotosUI
import SwiftUI
import UniformTypeIdentifiers
import Vision
import VisionKit

private func readFile(_ url: URL) throws -> Data {
	let access = url.startAccessingSecurityScopedResource()
	defer { if access { url.stopAccessingSecurityScopedResource() } }
	let handle = try FileHandle(forReadingFrom: url)
	defer { try? handle.close() }
	var data = Data()
	while let block = try handle.read(upToCount: 65536), !block.isEmpty {
		guard data.count + block.count <= Core.limit else { throw ClientError.request }
		data.append(block)
	}
	return data
}

private func decode(_ data: Data) throws -> [Connection] {
	guard data.count <= Core.limit else { throw ClientError.request }
	guard let source = CGImageSourceCreateWithData(data as CFData, nil) else {
		return try Core.connections(data)
	}
	let options: [CFString: Any] = [
		kCGImageSourceCreateThumbnailFromImageAlways: true,
		kCGImageSourceCreateThumbnailWithTransform: true,
		kCGImageSourceThumbnailMaxPixelSize: 2048
	]
	guard let image = CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary) else {
		throw ClientError.request
	}
	let request = VNDetectBarcodesRequest()
	request.symbologies = [.qr]
	try VNImageRequestHandler(cgImage: image, options: [:]).perform([request])
	let codes = (request.results ?? []).compactMap { $0.payloadStringValue }
	guard codes.count == 1, let code = codes.first else { throw ClientError.request }
	return try Core.connections(Data(code.utf8))
}

private struct Scanner: UIViewControllerRepresentable {
	let finish: (String?) -> Void

	@MainActor final class Coordinator: NSObject, DataScannerViewControllerDelegate {
		var finish: ((String?) -> Void)?
		init(_ finish: @escaping (String?) -> Void) { self.finish = finish }

		func complete(_ code: String?) {
			finish?(code)
			finish = nil
		}

		func dataScanner(_ scanner: DataScannerViewController, didAdd items: [RecognizedItem], allItems: [RecognizedItem]) {
			for case let .barcode(barcode) in items {
				if let code = barcode.payloadStringValue {
					scanner.stopScanning()
					complete(code)
					return
				}
			}
		}

		func dataScanner(_ scanner: DataScannerViewController, becameUnavailableWithError error: DataScannerViewController.ScanningUnavailable) {
			complete(nil)
		}
	}

	func makeCoordinator() -> Coordinator { Coordinator(finish) }
	func makeUIViewController(context: Context) -> DataScannerViewController {
		let scanner = DataScannerViewController(recognizedDataTypes: [.barcode(symbologies: [.qr])],
			qualityLevel: .accurate, recognizesMultipleItems: false, isHighlightingEnabled: true)
		scanner.delegate = context.coordinator
		let coordinator = context.coordinator
		Task { @MainActor in
			guard coordinator.finish != nil else { return }
			do { try scanner.startScanning() } catch { coordinator.complete(nil) }
		}
		return scanner
	}

	func updateUIViewController(_ controller: DataScannerViewController, context: Context) {}
	static func dismantleUIViewController(_ controller: DataScannerViewController, coordinator: Coordinator) {
		coordinator.finish = nil
		controller.stopScanning()
	}
}

struct ImportView: View {
	@Environment(\.dismiss) private var dismiss
	@Environment(\.scenePhase) private var phase
	@ObservedObject var model: Model
	@State private var input = ""
	@State private var choices: [Connection] = []
	@State private var selected: Profile?
	@State private var file = false
	@State private var camera = false
	@State private var photo: PhotosPickerItem?
	@State private var busy = false
	@State private var failed = false

	private func load(_ read: @escaping @Sendable () async throws -> Data) {
		guard !busy else { return }
		busy = true
		choices = []
		Task {
			defer { busy = false }
			do {
				choices = try await Task.detached { try decode(await read()) }.value
				input = ""
			} catch { failed = true }
		}
	}

	var body: some View {
		NavigationStack {
			Form {
				if !choices.isEmpty {
					Section {
						ForEach(choices) { connection in
							Button(connection.label) { selected = Profile(connection) }
						}
					} header: {
						Text(text("Проверьте адрес и выберите выход", "Check the address and choose an upstream", "核对地址并选择出口"))
					}
				}
				Section {
					Button {
						Task {
							let granted = await AVCaptureDevice.requestAccess(for: .video)
							if granted && DataScannerViewController.isAvailable { camera = true } else { failed = true }
						}
					} label: {
						Label(text("Сканировать QR-код", "Scan QR code", "扫描二维码"), systemImage: "qrcode.viewfinder")
					}
					.disabled(!DataScannerViewController.isSupported)
					PhotosPicker(selection: $photo, matching: .images) {
						Label(text("QR-код из Фото", "QR code from Photos", "从照片中读取二维码"), systemImage: "photo")
					}
					Button { file = true } label: {
						Label(text("Открыть файл", "Open file", "打开文件"), systemImage: "doc")
					}
				}
				Section {
					TextEditor(text: $input)
						.font(.system(.body, design: .monospaced))
						.autocorrectionDisabled()
						.textInputAutocapitalization(.never)
						.frame(minHeight: 116)
						.onChange(of: input) { value in if !value.isEmpty { choices = [] } }
					Button(text("Прочитать", "Read connection", "读取连接")) {
						let data = Data(input.utf8)
						load { data }
					}
					.disabled(input.isEmpty || input.utf8.count > Core.limit)
				} header: {
					Text(text("Вставьте ссылку или YAML", "Paste a link or YAML", "粘贴链接或 YAML"))
				} footer: {
					Text(text("Ссылки и QR-коды содержат секреты. Из файла переносится только выбранный выход.", "Links and QR codes contain secrets. Only the selected upstream is imported.", "链接和二维码包含密钥。只会导入所选的出口。"))
				}
			}
			.disabled(busy)
			.overlay { if busy { ProgressView() } }
			.opacity(phase == .active ? 1 : 0)
			.navigationTitle(text("Импорт", "Import", "导入"))
			.toolbar {
				ToolbarItem(placement: .cancellationAction) {
					Button(text("Закрыть", "Close", "关闭")) { dismiss() }
				}
			}
			.onChange(of: photo) { item in
				guard let item else { return }
				photo = nil
				load {
					guard let data = try await item.loadTransferable(type: Data.self) else { throw ClientError.request }
					return data
				}
			}
			.fileImporter(isPresented: $file, allowedContentTypes: [.data]) { result in
				if case .success(let url) = result { load { try readFile(url) } }
				else { failed = true }
			}
			.sheet(isPresented: $camera) {
				NavigationStack {
					Scanner { code in
						camera = false
						if let code { load { Data(code.utf8) } } else { failed = true }
					}
					.ignoresSafeArea(edges: .bottom)
					.toolbar {
						ToolbarItem(placement: .cancellationAction) {
							Button(text("Отмена", "Cancel", "取消")) { camera = false }
						}
					}
				}
			}
			.sheet(item: $selected) { profile in
				Editor(model: model, draft: profile) { dismiss() }
			}
			.alert(text("Не удалось импортировать", "Import failed", "导入失败"), isPresented: $failed) {
				Button("OK") {}
			} message: {
				Text(text("Проверьте доступ к камере, ссылку или файл до 4 МиБ с одним QR-кодом или YAML.", "Check camera access, the link or a file up to 4 MiB containing one QR code or YAML.", "请检查相机权限、链接或文件。文件上限为 4 MiB，内容应为一个二维码或 YAML。"))
			}
		}
	}
}
