// AVAudioEngine owns the input tap. Recognition and lifecycle changes run on
// the main queue. The tap only appends audio and updates its atomic peak.
#import <AVFoundation/AVFoundation.h>
#import <Speech/Speech.h>

typedef NS_ENUM(int, TCVoiceState) {
    TCPending, TCListening, TCFinished, TCDenied, TCUnavailable, TCFailed, TCNoBundle
};

@interface TCVoice : NSObject
@property(nonatomic) TCVoiceState state;
@property(nonatomic, strong) AVAudioEngine *engine;
@property(nonatomic, strong) SFSpeechRecognizer *recognizer;
@property(nonatomic, strong) SFSpeechRecognitionTask *task;
@property(nonatomic, copy) NSString *text;
@property(atomic) float peak;
@end

@implementation TCVoice
- (void)stop:(TCVoiceState)state {
    self.state = state;
    if (self.engine) {
        [self.engine stop];
        [self.engine.inputNode removeTapOnBus:0];
        self.engine = nil;
    }
    [self.task cancel];
    self.task = nil;
    self.recognizer = nil;
}

- (void)listen {
    if (self.state != TCPending) return;
    self.recognizer = [[SFSpeechRecognizer alloc] initWithLocale:NSLocale.currentLocale];
    if (!self.recognizer.available) { [self stop:TCUnavailable]; return; }
    self.recognizer.queue = NSOperationQueue.mainQueue;
    SFSpeechAudioBufferRecognitionRequest *request = [SFSpeechAudioBufferRecognitionRequest new];
    request.shouldReportPartialResults = YES;
    request.requiresOnDeviceRecognition = self.recognizer.supportsOnDeviceRecognition;
    AVAudioEngine *engine = [AVAudioEngine new];
    AVAudioInputNode *node = engine.inputNode;
    AVAudioFormat *format = [node outputFormatForBus:0];
    if (!format.channelCount || !format.sampleRate) { [self stop:TCUnavailable]; return; }

    __weak TCVoice *weak = self;
    [node installTapOnBus:0 bufferSize:1024 format:format block:^(AVAudioPCMBuffer *buf, AVAudioTime *time __attribute__((unused))) {
        [request appendAudioPCMBuffer:buf];
        if (buf.floatChannelData) {
            float peak = 0;
            const float *samples = buf.floatChannelData[0];
            for (AVAudioFrameCount i=0; i<buf.frameLength; i++) peak = fmaxf(peak, fabsf(samples[i*buf.stride]));
            weak.peak = peak;
        }
    }];
    self.engine = engine;
    self.state = TCListening;
    self.task = [self.recognizer recognitionTaskWithRequest:request resultHandler:^(SFSpeechRecognitionResult *result, NSError *error) {
        TCVoice *voice = weak;
        if (!voice || voice.state != TCListening) return;
        if (result.bestTranscription.formattedString.length) voice.text = result.bestTranscription.formattedString;
        if (result.final || error) [voice stop:error && !voice.text.length ? TCFailed : TCFinished];
    }];
    if (!self.task || ![engine startAndReturnError:nil]) [self stop:TCFailed];
}

- (void)authorize {
    NSBundle *bundle = NSBundle.mainBundle;
    if (![bundle objectForInfoDictionaryKey:@"NSMicrophoneUsageDescription"] ||
        ![bundle objectForInfoDictionaryKey:@"NSSpeechRecognitionUsageDescription"]) {
        self.state = TCNoBundle;
        return;
    }
    __weak TCVoice *weak = self;
    [SFSpeechRecognizer requestAuthorization:^(SFSpeechRecognizerAuthorizationStatus status) {
        dispatch_async(dispatch_get_main_queue(), ^{
            if (!weak || weak.state != TCPending) return;
            if (status != SFSpeechRecognizerAuthorizationStatusAuthorized) { weak.state = TCDenied; return; }
            [AVCaptureDevice requestAccessForMediaType:AVMediaTypeAudio completionHandler:^(BOOL allowed) {
                dispatch_async(dispatch_get_main_queue(), ^{
                    if (allowed) [weak listen];
                    else weak.state = TCDenied;
                });
            }];
        });
    }];
}
@end

void *tc_voice_start(void) {
    TCVoice *voice = [TCVoice new];
    [voice authorize];
    return (__bridge_retained void *)voice;
}

int tc_voice_poll(void *handle, const char **text, float *peak) {
    TCVoice *voice = (__bridge TCVoice *)handle;
    *text = voice.text.UTF8String;
    *peak = voice.peak;
    return voice.state;
}

void tc_voice_drop(void *handle) {
    TCVoice *voice = (__bridge_transfer TCVoice *)handle;
    [voice stop:TCFinished];
}
